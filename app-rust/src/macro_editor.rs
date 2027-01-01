//! Редактор макросов. Макрос собирается из блоков, как алгоритм: блоки идут сверху вниз,
//! «Повторить» охватывает другие. Всё меняется в своей копии и попадает в файл только при
//! сохранении. Рисует редактор `macro_ui`.
use crate::i18n::tr;
use crate::{
    draft_field::{to_bytes, to_units, DraftCommand},
    form::Line,
    jni_bridge, lock,
    macro_player::{self, Trigger},
    macros::{self, Book, Button, Mode, Snippet, MAX_DELAY, MAX_REPEAT},
    talk::Sel,
    Root,
};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::atomic::{AtomicI32, Ordering},
};

/// Строка алгоритма. Повтор хранится началом и концом, поэтому блоки двигаются как в списке.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Step(Value),
    Open(u32),
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Name,
    Text,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    List,
    Edit,
    Error,
}
/// Что открыто внизу вместо набора блоков.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sheet {
    None,
    Text,
    Keys,
    Delay,
    Count,
    Call,
    Delete,
    Leave,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Text,
    Keys,
    Delay,
    Repeat,
    Prompt,
    Clip,
    Call,
}
#[derive(Clone, Copy, Debug)]
pub enum Action {
    New,
    List,
    Open(usize),
    Run(usize),
    Back,
    Save,
    Discard,
    Copy,
    Delete,
    ConfirmDelete,
    Mode(Mode),
    Name,
    /// Новый блок на месте курсора.
    Add(Kind),
    /// Касание блока: настроить его и продолжать после него.
    Row(usize),
    Remove(usize),
    /// Курсор сразу под шапкой.
    Top,
    Key(&'static str),
    Mod(&'static str),
    Ms(u32),
    Count(u32),
    Call(usize),
    /// Нажимать ли Enter после текста.
    Enter(bool),
    Snippet(usize),
    Star,
    /// Закрыть нижнюю панель.
    Done,
    /// Касание поля или пункт его меню.
    Edit(DraftCommand),
    /// Перестановка в списке и растягивание повтора за нижний край.
    Grab(usize),
    Drag(usize),
    /// Блок отрывают от алгоритма или берут из набора и несут за пальцем.
    Lift(usize),
    Take(Kind),
    /// Над каким местом его держат. `None` — не над алгоритмом.
    Over(Option<usize>),
    Drop,
    /// Жест прерван: блок возвращается туда, откуда его взяли.
    Return,
}
use Action as A;

/// Блоки в руке. В `rows` их в это время нет.
pub struct Carry {
    pub part: Vec<Row>,
    pub to: Option<usize>,
    /// Откуда взяты. `None` — из набора.
    pub home: Option<usize>,
}

pub struct Editor {
    pub book: Book,
    /// Как книга лежит в файле и какой была, когда открыли макрос.
    stored: Book,
    clean: Book,
    /// Правим кнопки окон, а не терминала.
    pub windows: bool,
    pub page: Page,
    /// Макрос открыт прямо с панели: после него список не нужен.
    direct: bool,
    pub index: usize,
    pub rows: Vec<Row>,
    /// Куда встанет следующий блок.
    pub at: usize,
    /// Блок, который настраивают в нижней панели.
    pub cur: Option<usize>,
    pub sheet: Sheet,
    field: Option<(Field, i32)>,
    /// Выделение в открытом поле и открыто ли его меню.
    sel: Sel,
    pub menu: bool,
    pub mods: Vec<&'static str>,
    pub drag: Option<usize>,
    pub carry: Option<Carry>,
    pub error: String,
}
#[derive(Debug, PartialEq)]
pub enum Effect {
    Stay,
    Close,
    /// Записать книгу и остаться в списке.
    Write,
    /// Записать книгу и выйти из макроса.
    Save,
    Run(usize),
}

/// Раскладывает шаги в строки.
fn unfold(steps: &[Value], out: &mut Vec<Row>) {
    for s in steps {
        if s["t"] == "repeat" {
            out.push(Row::Open(macros::count(s)));
            unfold(macros::inner(s), out);
            out.push(Row::End);
        } else {
            out.push(Row::Step(s.clone()));
        }
    }
}
fn fold(rows: &[Row]) -> Vec<Value> {
    let mut stack = vec![(1, Vec::new())];
    for row in rows {
        match row {
            Row::Step(s) => stack.last_mut().unwrap().1.push(s.clone()),
            Row::Open(n) => stack.push((*n, Vec::new())),
            Row::End if stack.len() > 1 => {
                let (n, steps) = stack.pop().unwrap();
                stack.last_mut().unwrap().1.push(json!({"t":"repeat","n":n,"steps":steps}));
            }
            Row::End => {}
        }
    }
    stack.swap_remove(0).1
}
/// Сколько строк занимает блок вместе со всем, что внутри.
pub fn span(rows: &[Row], i: usize) -> usize {
    let mut depth = 0;
    if matches!(rows.get(i), Some(Row::Open(_))) {
        for (n, row) in rows[i..].iter().enumerate() {
            depth += match row {
                Row::Open(_) => 1,
                Row::End => -1,
                Row::Step(_) => 0,
            };
            if depth == 0 {
                return n + 1;
            }
        }
    }
    1
}
/// Насколько вложена каждая строка. Начало и конец повтора стоят снаружи.
pub fn depths(rows: &[Row]) -> Option<Vec<usize>> {
    let mut depth = 0usize;
    let all = rows.iter().map(|row| match row {
        Row::Step(_) => Some(depth),
        Row::Open(_) => {
            depth += 1;
            Some(depth - 1)
        }
        Row::End => {
            depth = depth.checked_sub(1)?;
            Some(depth)
        }
    });
    let all = all.collect::<Option<Vec<_>>>()?;
    (depth == 0).then_some(all)
}

fn text_of(step: &Value) -> (&str, bool) {
    let s = step["s"].as_str().unwrap_or("");
    s.strip_suffix('\r').map_or((s, false), |s| (s, true))
}
fn text_step(text: &str, enter: bool) -> Value {
    json!({"t":"text","s":format!("{text}{}", if enter { "\r" } else { "" })})
}
fn short(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or("").trim();
    let mut out: String = line.chars().take(24).collect();
    if out.len() < line.len() {
        out.push('…');
    }
    out
}

impl Editor {
    pub fn new(book: Book, windows: bool) -> Self {
        Self {
            stored: book.clone(),
            clean: book.clone(),
            book,
            windows,
            page: Page::List,
            direct: false,
            index: 0,
            rows: vec![],
            at: 0,
            cur: None,
            sheet: Sheet::None,
            field: None,
            sel: (0, 0),
            menu: false,
            mods: vec![],
            drag: None,
            carry: None,
            error: String::new(),
        }
    }
    pub fn button(&self) -> &Button {
        &self.book.items[self.index]
    }
    pub fn focused(&self, field: Field) -> bool {
        self.field.is_some_and(|f| f.0 == field)
    }
    fn focus(&mut self, field: Field) {
        static TOKEN: AtomicI32 = AtomicI32::new(3);
        self.field = Some((field, TOKEN.fetch_add(1, Ordering::Relaxed)));
        let end = self.value().len();
        (self.sel, self.menu) = ((end, end), false);
    }
    /// Открыто ли поле, в которое печатают.
    pub fn typing(&self) -> bool {
        self.field.is_some()
    }
    /// Выделение открытого поля. Оно могло остаться от прежнего текста, поэтому подгоняется.
    pub fn sel(&self) -> Sel {
        let text = self.value();
        (text.floor_char_boundary(self.sel.0), text.floor_char_boundary(self.sel.1))
    }
    pub fn marked(&self) -> (bool, bool) {
        let sel = self.sel();
        (sel.0 != sel.1, !self.value().is_empty())
    }
    /// Правит открытое поле. Второе значение — можно ли в нём начинать новую строку.
    pub fn line<T>(&mut self, f: impl FnOnce(&mut Line, bool) -> T) -> Option<T> {
        let (field, token) = self.field?;
        let mut line = Line { text: self.value(), sel: self.sel(), menu: self.menu };
        let result = f(&mut line, field == Field::Text);
        self.input(token, line.text, None);
        (self.sel, self.menu) = (line.sel, line.menu);
        Some(result)
    }
    /// Текст блока, который сейчас настраивают, и нажимается ли после него Enter.
    pub fn text(&self) -> (&str, bool) {
        match self.cur.and_then(|i| self.rows.get(i)) {
            Some(Row::Step(s)) => text_of(s),
            _ => ("", false),
        }
    }
    /// Готовый текст, который совпадает с набранным.
    pub fn starred(&self) -> Option<usize> {
        let (text, enter) = self.text();
        self.book.snippets.iter().position(|s| s.text == text && s.enter == enter)
    }
    fn value(&self) -> String {
        match self.field {
            Some((Field::Name, _)) => self.button().name.clone(),
            Some((Field::Text, _)) => self.text().0.into(),
            None => String::new(),
        }
    }
    /// Новый текст поля. `place` — выделение в единицах Android, без него курсор встаёт в конец.
    pub fn input(&mut self, token: i32, text: String, place: Option<[usize; 2]>) {
        if self.field.is_none_or(|f| f.1 != token) {
            return;
        }
        self.menu &= self.value() == text;
        let [start, end] = place.map_or([text.len(); 2], |p| p.map(|at| to_bytes(&text, at)));
        self.sel = (start, end);
        match self.field {
            Some((Field::Name, t)) if t == token => self.book.items[self.index].name = text,
            Some((Field::Text, t)) if t == token => self.set_text(&text, self.text().1),
            _ => {}
        }
    }
    #[cfg(test)]
    pub fn type_text(&mut self, text: &str) {
        self.input(self.field.unwrap().1, text.into(), None);
    }
    fn set_text(&mut self, text: &str, enter: bool) {
        if let Some(Row::Step(s)) = self.cur.and_then(|i| self.rows.get_mut(i)) {
            *s = text_step(text, enter);
            self.keep();
        }
    }
    /// Переносит строки в книгу.
    fn keep(&mut self) {
        self.book.items[self.index].steps = fold(&self.rows);
    }
    pub fn dirty(&self) -> bool {
        self.book != self.clean
    }
    /// Имя, если его не придумали: первый блок макроса.
    pub fn auto_name(&self) -> String {
        let first = self.rows.iter().find_map(|r| match r {
            Row::Step(s) => Some(short(crate::macro_ui::value(&self.book, s).trim_end_matches('↵'))),
            _ => None,
        });
        first.filter(|s| !s.is_empty()).unwrap_or_else(|| tr("Макрос", "Macro").into())
    }

    fn edit(&mut self, index: usize) {
        let Some(b) = self.book.items.get_mut(index) else { return };
        // Повтор всего макроса теперь такой же блок, как остальные.
        let n = std::mem::replace(&mut b.repeat, 1).min(MAX_REPEAT);
        if n > 1 && !b.steps.is_empty() {
            let steps = std::mem::take(&mut b.steps);
            b.steps.push(json!({"t":"repeat","n":n,"steps":steps}));
        }
        self.rows.clear();
        unfold(&b.steps, &mut self.rows);
        (self.index, self.at, self.page) = (index, self.rows.len(), Page::Edit);
        self.close_sheet();
        self.clean = self.book.clone();
    }
    fn close_sheet(&mut self) {
        // Пустой «Напечатать» ничего не делает.
        if let (Sheet::Text, Some(i)) = (self.sheet, self.cur) {
            if self.text().0.is_empty() {
                self.remove(i);
            }
        }
        (self.sheet, self.cur, self.field, self.menu) = (Sheet::None, None, None, false);
        self.mods.clear();
    }
    /// Закрывает панель перед действием со строкой `i` и говорит, где она теперь.
    fn settle(&mut self, i: usize) -> Option<usize> {
        let (before, cur) = (self.rows.len(), self.cur);
        self.close_sheet();
        match cur.filter(|_| self.rows.len() < before) {
            Some(c) if c == i => None,
            Some(c) if c < i => Some(i - 1),
            _ => Some(i),
        }
        .filter(|&i| i < self.rows.len())
    }
    fn remove(&mut self, i: usize) {
        let end = i + span(&self.rows, i);
        if end > i + 1 {
            // Блоки внутри повтора остаются на месте.
            self.rows.remove(end - 1);
            self.at -= usize::from(self.at >= end);
        }
        self.rows.remove(i);
        self.at -= usize::from(self.at > i);
        self.keep();
    }
    fn insert(&mut self, step: Value) {
        self.rows.insert(self.at, Row::Step(step));
        self.at += 1;
        self.keep();
    }
    /// Меняет настраиваемый блок или ставит новый.
    fn put(&mut self, step: Value) {
        match self.cur.and_then(|i| self.rows.get_mut(i)) {
            Some(row) => *row = Row::Step(step),
            None => return self.insert(step),
        }
        self.keep();
        self.close_sheet();
    }
    fn setup(&mut self, i: usize, sheet: Sheet) {
        (self.cur, self.sheet) = (Some(i), sheet);
        if sheet == Sheet::Text {
            self.focus(Field::Text);
        }
    }
    /// Строки нового блока.
    fn fresh(&self, kind: Kind) -> Vec<Row> {
        let step = match kind {
            Kind::Repeat => return vec![Row::Open(2), Row::End],
            // Чаще всего печатают команду, поэтому Enter включён сразу.
            Kind::Text => text_step("", !self.windows),
            Kind::Delay => json!({"t":"delay","ms":500}),
            Kind::Prompt => json!({"t":"prompt"}),
            Kind::Clip => json!({"t":"clip"}),
            Kind::Keys => json!({"t":"key","k":"ENTER","a":"tap"}),
            Kind::Call => {
                let other = self.book.items.iter().enumerate().find(|(i, _)| *i != self.index);
                other.map_or(Value::Null, |(_, b)| json!({"t":"macro","k":b.name,"s":b.id}))
            }
        };
        vec![Row::Step(step)]
    }
    /// Ставит новый блок и сразу открывает его настройку.
    fn place(&mut self, i: usize, rows: Vec<Row>) {
        self.at = i + rows.len();
        self.rows.splice(i..i, rows);
        self.keep();
        self.open_row(i);
    }
    /// Открывает настройку блока; следующий встанет после него.
    fn open_row(&mut self, i: usize) {
        self.at = i + 1;
        let sheet = match &self.rows[i] {
            Row::Open(_) => Sheet::Count,
            Row::End => Sheet::None,
            Row::Step(s) => match s["t"].as_str().unwrap_or("key") {
                "text" => Sheet::Text,
                "delay" => Sheet::Delay,
                "macro" => Sheet::Call,
                "key" | "combo" | "hold" => {
                    let mods = s["mods"].as_str().unwrap_or("");
                    self.mods = ["CTRL", "ALT", "SHIFT"].into_iter().filter(|m| mods.split('+').any(|s| s == *m)).collect();
                    Sheet::Keys
                }
                _ => Sheet::None,
            },
        };
        if sheet != Sheet::None {
            self.setup(i, sheet);
        }
    }
    /// Переносит блок так, чтобы он встал на место строки `to`.
    fn shift(&mut self, to: usize) {
        let Some(from) = self.drag else { return };
        if self.page == Page::List {
            if to < self.book.items.len() {
                let b = self.book.items.remove(from);
                self.book.items.insert(to, b);
                self.drag = Some(to);
            }
            return;
        }
        let mut rows = self.rows.clone();
        let part: Vec<Row> = rows.drain(from..from + span(&self.rows, from)).collect();
        let to = to.min(rows.len());
        let end = to + part.len();
        rows.splice(to..to, part);
        // Конец повтора не может оказаться выше начала.
        if depths(&rows).is_some() {
            (self.rows, self.drag, self.at) = (rows, Some(to), end);
            self.keep();
        }
    }
    pub fn update(&mut self, action: Action) -> Result<Effect, String> {
        self.error.clear();
        if self.carry.is_some() && !matches!(action, A::Over(_) | A::Drop | A::Return) {
            self.update(A::Return)?;
        }
        match action {
            A::List => self.page = Page::List,
            A::New => {
                self.close_sheet();
                self.book.items.push(Button::new());
                self.edit(self.book.items.len() - 1);
            }
            A::Open(i) => self.edit(i),
            A::Run(i) => return Ok(Effect::Run(i)),
            A::Back => {
                if self.sheet != Sheet::None {
                    self.close_sheet();
                } else if self.page != Page::Edit {
                    return Ok(Effect::Close);
                } else if self.dirty() {
                    self.field = None;
                    self.sheet = Sheet::Leave;
                } else {
                    return self.update(A::Discard);
                }
            }
            A::Discard => {
                self.close_sheet();
                self.book = self.stored.clone();
                if self.direct {
                    return Ok(Effect::Close);
                }
                self.page = Page::List;
            }
            A::Save => {
                self.close_sheet();
                self.book.validate(self.index)?;
                let name = self.button().name.trim().to_owned();
                let name = if name.is_empty() { self.auto_name() } else { name };
                self.book.items[self.index].name = name;
                return Ok(Effect::Save);
            }
            A::Copy => {
                self.close_sheet();
                self.book.validate(self.index)?;
                let mut b = self.button().clone();
                b.id = macros::new_id();
                b.name = trf!("{} (копия)", "{} (copy)", if b.name.is_empty() { self.auto_name() } else { b.name });
                self.index += 1;
                self.book.items.insert(self.index, b);
            }
            A::Delete => {
                self.close_sheet();
                self.sheet = Sheet::Delete;
            }
            A::ConfirmDelete => {
                if let Some(b) = self.book.caller(&self.button().id) {
                    return Err(trf!("Этот макрос запускает «{}». Сначала уберите блок «Выполнить» там.", "This macro is run by “{}”. Remove the “Run” block there first.", b.name));
                }
                self.sheet = Sheet::None;
                // Незаконченные правки удаляемого макроса не нужны, остальные уже в файле.
                self.book.items.remove(self.index);
                return Ok(Effect::Save);
            }
            A::Mode(m) => self.book.items[self.index].mode = m,
            A::Name => {
                self.close_sheet();
                self.focus(Field::Name);
            }
            A::Top => {
                self.close_sheet();
                self.at = 0;
            }
            A::Add(kind) => {
                self.close_sheet();
                match kind {
                    // Клавиши и макрос сначала выбирают, а потом ставят.
                    Kind::Keys => self.sheet = Sheet::Keys,
                    Kind::Call => self.sheet = Sheet::Call,
                    _ => self.place(self.at, self.fresh(kind)),
                }
            }
            A::Row(i) => {
                let same = self.cur == Some(i);
                let Some(i) = self.settle(i).filter(|_| !same) else { return Ok(Effect::Stay) };
                // Один Enter — это клавиша, а не пустой текст.
                if matches!(&self.rows[i], Row::Step(s) if s["t"] == "text" && text_of(s).0.is_empty()) {
                    self.rows[i] = Row::Step(json!({"t":"key","k":"ENTER","a":"tap"}));
                    self.keep();
                }
                self.open_row(i);
            }
            A::Remove(i) => {
                if let Some(i) = self.settle(i) {
                    self.remove(i);
                }
            }
            A::Mod(m) => {
                if self.mods.contains(&m) {
                    self.mods.retain(|&v| v != m);
                } else {
                    self.mods.push(m);
                }
            }
            A::Key(k) => {
                let mods = std::mem::take(&mut self.mods).join("+");
                self.put(if mods.is_empty() {
                    json!({"t":"key","k":k,"a":"tap"})
                } else {
                    json!({"t":"combo","k":k,"mods":mods})
                });
            }
            A::Ms(ms) => {
                if let Some(Row::Step(s)) = self.cur.and_then(|i| self.rows.get_mut(i)) {
                    s["ms"] = u64::from(ms).min(MAX_DELAY).into();
                    self.keep();
                }
            }
            A::Count(n) => {
                if let Some(Row::Open(old)) = self.cur.and_then(|i| self.rows.get_mut(i)) {
                    *old = n.clamp(1, MAX_REPEAT);
                    self.keep();
                }
            }
            A::Call(i) => {
                let b = &self.book.items[i];
                self.put(json!({"t":"macro","k":b.name,"s":b.id}));
                self.close_sheet();
            }
            A::Enter(on) => {
                let text = self.text().0.to_owned();
                self.set_text(&text, on);
            }
            A::Snippet(i) => {
                let s = self.book.snippets[i].clone();
                self.set_text(&s.text, s.enter);
                self.focus(Field::Text);
            }
            A::Star => {
                let (text, enter) = self.text();
                if let Some(i) = self.starred() {
                    self.book.snippets.remove(i);
                } else if !text.trim().is_empty() {
                    let s = Snippet::new(short(text), text.into(), enter);
                    self.book.snippets.insert(0, s);
                }
            }
            A::Done => self.close_sheet(),
            A::Edit(command) => {
                if self.field.is_none() && self.sheet == Sheet::Text {
                    self.focus(Field::Text);
                }
                self.line(|line, lines| line.edit(command, lines));
            }
            A::Grab(i) => {
                self.drag = if self.page == Page::List { Some(i).filter(|&i| i < self.book.items.len()) } else { self.settle(i) };
            }
            A::Drag(to) => self.shift(to),
            A::Lift(i) => {
                if let Some(i) = self.settle(i) {
                    let part = self.rows.drain(i..i + span(&self.rows, i)).collect();
                    self.carry = Some(Carry { part, to: Some(i), home: Some(i) });
                    self.at = self.rows.len();
                }
            }
            A::Take(kind) => {
                self.close_sheet();
                self.carry = Some(Carry { part: self.fresh(kind), to: None, home: None });
            }
            A::Over(to) => {
                let end = self.rows.len();
                if let Some(c) = &mut self.carry {
                    c.to = to.map(|to| to.min(end));
                }
            }
            A::Return => {
                if let Some(Carry { part, home: Some(home), .. }) = self.carry.take() {
                    self.rows.splice(home..home, part);
                    self.at = self.rows.len();
                }
                self.drag = None;
            }
            A::Drop if self.carry.is_some() => {
                let Some(Carry { part, to, home }) = self.carry.take() else { return Ok(Effect::Stay) };
                match (to, home) {
                    (Some(to), None) => self.place(to, part),
                    (Some(to), Some(_)) => {
                        self.at = to + part.len();
                        self.rows.splice(to..to, part);
                        self.keep();
                    }
                    // Блок отпустили над набором: он удалён.
                    (None, _) => {
                        self.at = self.at.min(self.rows.len());
                        self.keep();
                    }
                }
            }
            A::Drop => {
                let moved = self.drag.take().is_some();
                if moved && self.page == Page::List && self.book != self.stored {
                    return Ok(Effect::Write);
                }
            }
        }
        Ok(Effect::Stay)
    }
}

impl Root {
    /// Клавиатура Android печатает в своё невидимое поле, ему нужен тот же текст и курсор. Своей клавиатуре
    /// и настоящим клавишам оно только мешало бы. Без `text` сообщается один курсор.
    pub(super) fn bind_editor(&mut self, text: bool) {
        let c = lock(&self.core);
        let Some((e, (field, token))) = c.editor.as_ref().and_then(|e| Some((e, e.field?))) else { return };
        let (value, sel) = (e.value(), e.sel());
        drop(c);
        if self.own_keyboard {
            return jni_bridge::set_draft(None);
        }
        if text {
            jni_bridge::set_editor(Some(&value), token, field == Field::Text);
        }
        jni_bridge::select_draft(to_units(&value, sel.0.min(sel.1)), to_units(&value, sel.0.max(sel.1)));
    }
    pub(super) fn edit_macros(&mut self, action: Action) {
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
            if !matches!(action, A::New | A::List | A::Open(_)) {
                return;
            }
            lock(&self.core).player.stop();
            match if windows { Book::load_windows(&path) } else { Book::load(&path) } {
                Ok(book) => {
                    lock(&self.core).set_macros(windows, book.clone());
                    Editor { direct: !matches!(action, A::List), ..Editor::new(book, windows) }
                }
                Err(e) => {
                    let mut ed = Editor::new(Book::default(), windows);
                    ed.page = Page::Error;
                    ed.error = trf!("Не удалось открыть {file}. {e}", "Could not open {file}. {e}");
                    lock(&self.core).editor = Some(ed);
                    return;
                }
            }
        };
        if editor.page == Page::Error {
            return;
        }
        let old = editor.field;
        let (rows, page) = (editor.rows.len(), editor.page);
        let before = editor.value();
        let mut run = None;
        let mut close = false;
        match editor.update(action) {
            Ok(Effect::Stay) => (),
            Ok(Effect::Close) => close = true,
            Ok(Effect::Run(i)) => (close, run) = (true, Some(i)),
            Ok(effect) => match editor.book.save(&path) {
                Ok(()) => {
                    let mut c = lock(&self.core);
                    c.player.stop();
                    c.set_macros(windows, editor.book.clone());
                    editor.stored = editor.book.clone();
                    if effect == Effect::Save {
                        (close, editor.page) = (editor.direct, Page::List);
                    }
                }
                Err(e) => {
                    editor.error = trf!("Не удалось сохранить. {e}", "Could not save. {e}");
                    if effect == Effect::Write || matches!(action, A::ConfirmDelete) {
                        editor.book = editor.stored.clone();
                        editor.page = Page::List;
                    }
                }
            },
            Err(e) => editor.error = e,
        }
        if editor.page != page {
            self.macro_view.scroll.set_offset(Default::default());
        } else if editor.rows.len() > rows {
            // Шапка тоже строка прокрутки, поэтому последний добавленный блок — это `at`.
            self.macro_view.scroll.scroll_to_item(editor.at);
        }
        let field = editor.field.filter(|_| !close);
        let same = editor.value() == before;
        if !close {
            lock(&self.core).editor = Some(editor);
        }
        // Какая клавиатура нужна, зависит от того, куда теперь печатают.
        self.sync_route();
        if old != field {
            if field.is_some() {
                self.bind_editor(true);
                self.set_keyboard(true);
            } else {
                self.set_keyboard(false);
                jni_bridge::set_draft(None);
            }
        } else if let (Some(_), A::Edit(command)) = (field, action) {
            self.bind_editor(!same);
            if matches!(command, DraftCommand::Tap(_)) {
                self.set_keyboard(true);
            }
        }
        if let Some(i) = run {
            macro_player::start(&self.core, i, Trigger::Tap);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank() -> Editor {
        let mut e = Editor::new(Book::default(), false);
        e.update(A::New).unwrap();
        e
    }
    fn token(e: &Editor) -> i32 {
        e.field.unwrap().1
    }
    /// Алгоритм одной строкой: `2[a b]`.
    fn plan(e: &Editor) -> String {
        let one = |r: &Row| match r {
            Row::Step(s) => format!("{} ", crate::macro_ui::value(&e.book, s)),
            Row::Open(n) => format!("{n}["),
            Row::End => "] ".into(),
        };
        e.rows.iter().map(one).collect()
    }

    #[test]
    fn blocks_are_added_nested_named_and_saved() {
        let mut e = blank();
        assert!(!e.dirty());
        assert!(e.update(A::Save).is_err(), "пустой макрос не сохраняется");
        e.update(A::Add(Kind::Text)).unwrap();
        e.input(token(&e) - 1, "не то поле".into(), None);
        assert_eq!(e.text(), ("", true));
        e.input(token(&e), "git fetch".into(), None);
        e.update(A::Star).unwrap();
        assert_eq!((e.book.snippets[0].text.as_str(), e.starred()), ("git fetch", Some(0)));
        e.update(A::Enter(true)).unwrap();
        assert_eq!(e.text(), ("git fetch", true));
        e.update(A::Add(Kind::Repeat)).unwrap();
        e.update(A::Count(3)).unwrap();
        e.update(A::Add(Kind::Keys)).unwrap();
        e.update(A::Mod("CTRL")).unwrap();
        e.update(A::Key("X")).unwrap();
        e.update(A::Key("ENTER")).unwrap();
        // Клавиши добавляются подряд, пока панель открыта.
        assert_eq!((e.sheet, e.at), (Sheet::Keys, 4));
        assert_eq!(plan(&e), "git fetch↵ 3[Ctrl+X Enter ] ");
        assert_eq!(e.update(A::Save), Ok(Effect::Save));
        assert_eq!(e.button().name, "git fetch");
        assert_eq!(e.button().steps[1], json!({"t":"repeat","n":3,"steps":[
            {"t":"combo","k":"X","mods":"CTRL"},{"t":"key","k":"ENTER","a":"tap"}]}));
    }

    #[test]
    fn editing_a_block_replaces_it_and_empty_text_disappears() {
        let mut e = blank();
        e.update(A::Add(Kind::Keys)).unwrap();
        e.update(A::Key("A")).unwrap();
        e.update(A::Key("B")).unwrap();
        e.update(A::Row(0)).unwrap();
        e.update(A::Key("C")).unwrap();
        assert_eq!((plan(&e).as_str(), e.sheet, e.at), ("C B ", Sheet::None, 1));
        e.update(A::Add(Kind::Text)).unwrap();
        assert_eq!(e.rows.len(), 3);
        // Касание блока ниже закрывает пустой текст и попадает туда, куда ткнули.
        e.update(A::Row(2)).unwrap();
        assert_eq!((plan(&e).as_str(), e.cur), ("C B ", Some(1)));
        e.update(A::Add(Kind::Text)).unwrap();
        e.update(A::Remove(2)).unwrap();
        assert_eq!(plan(&e), "C B ");
        e.update(A::Add(Kind::Delay)).unwrap();
        e.update(A::Ms(999_999)).unwrap();
        e.update(A::Remove(2)).unwrap();
        assert_eq!(plan(&e), "C B ");
    }

    #[test]
    fn dragging_keeps_repeats_whole() {
        let mut e = blank();
        e.rows = vec![Row::Open(2), Row::Step(json!({"t":"key","k":"A"})), Row::End, Row::Step(json!({"t":"key","k":"B"}))];
        let mut go = |from, to| {
            e.update(A::Grab(from)).unwrap();
            e.update(A::Drag(to)).unwrap();
            e.update(A::Drop).unwrap();
            plan(&e)
        };
        assert_eq!(go(0, 1), "B 2[A ] ");
        // Блок заходит внутрь и выходит.
        assert_eq!(go(0, 1), "2[B A ] ");
        assert_eq!(go(1, 3), "2[A ] B ");
        // Конец растягивает повтор, но не уходит выше начала.
        assert_eq!(go(2, 3), "2[A B ] ");
        assert_eq!(go(3, 0), "2[A B ] ");
        e.update(A::Remove(0)).unwrap();
        assert_eq!(plan(&e), "A B ");
        assert_eq!(e.at, 2);
    }

    #[test]
    fn blocks_are_carried_in_out_and_away() {
        let mut e = blank();
        let mut go = |all: &[Action]| {
            for a in all {
                e.update(*a).unwrap();
            }
            (plan(&e), e.sheet)
        };
        // Из набора в алгоритм: блок встаёт и сразу настраивается.
        assert_eq!(go(&[A::Take(Kind::Repeat), A::Over(Some(9)), A::Drop]), ("2[] ".into(), Sheet::Count));
        assert_eq!(go(&[A::Take(Kind::Keys), A::Over(Some(1)), A::Drop, A::Key("A")]), ("2[A ] ".into(), Sheet::None));
        assert_eq!(go(&[A::Take(Kind::Clip), A::Drop]).0, "2[A ] ", "мимо алгоритма");
        assert_eq!(go(&[A::Take(Kind::Clip), A::Over(Some(0)), A::Drop]).0, "Буфер 2[A ] ");
        // Повтор несут вместе с содержимым.
        assert_eq!(go(&[A::Lift(1)]).0, "Буфер ");
        assert_eq!(go(&[A::Over(Some(0)), A::Drop]).0, "2[A ] Буфер ");
        assert_eq!(go(&[A::Lift(3), A::Over(Some(1)), A::Drop]).0, "2[Буфер A ] ");
        // Прерванный жест и «Назад» возвращают блок.
        assert_eq!(go(&[A::Lift(0), A::Over(None), A::Return]).0, "2[Буфер A ] ");
        assert_eq!(go(&[A::Lift(0), A::Over(None), A::Mod("CTRL")]).0, "2[Буфер A ] ");
        assert_eq!(go(&[A::Lift(1), A::Over(None), A::Drop]).0, "2[A ] ");
        assert_eq!(e.button().steps, fold(&e.rows));
    }

    #[test]
    fn leaving_asks_only_about_real_changes() {
        let mut book = Book::default();
        book.items[0].repeat = 4;
        let id = book.items[0].id.clone();
        book.items[1].steps = vec![json!({"t":"repeat","n":2,"steps":[{"t":"macro","s":id}]})];
        let mut e = Editor::new(book.clone(), false);
        e.update(A::Open(0)).unwrap();
        assert_eq!(plan(&e), "4[Ctrl+C ] ");
        assert_eq!(e.update(A::Back), Ok(Effect::Stay));
        assert!(e.page == Page::List && e.book == book, "просмотр ничего не меняет");
        e.update(A::Open(0)).unwrap();
        assert!(e.update(A::ConfirmDelete).is_err(), "макрос нужен другому");
        e.update(A::Mode(Mode::Loop)).unwrap();
        e.update(A::Back).unwrap();
        assert_eq!(e.sheet, Sheet::Leave);
        e.update(A::Discard).unwrap();
        assert!(e.page == Page::List && e.book == book);
        e.direct = true;
        e.update(A::New).unwrap();
        assert_eq!(e.update(A::Back), Ok(Effect::Close));
        // Порядок в списке записывается сразу.
        e.page = Page::List;
        e.update(A::Grab(0)).unwrap();
        e.update(A::Drag(2)).unwrap();
        assert_eq!(e.update(A::Drop), Ok(Effect::Write));
        assert_eq!(e.book.items[2].id, id);
    }
}

//! Панелька над буквами своей клавиатуры. Вкладки всегда на одном месте: макросы, клавиши из `extra-keys`,
//! текст, перевод и калькулятор, а под ними содержимое открытой. Буквы остаются, их место занимают только
//! цифры калькулятора и развёрнутая сетка макросов или клавиш.
use crate::{
    calc::Press,
    draft_field::{self, DraftCommand, Look},
    i18n::tr,
    icons::{icon_control, Control},
    jni_bridge::haptic,
    lock,
    macro_editor::Action as Edit,
    softkeys::{self, Cap, Skin, Tab},
    talk::{self, State},
    translate::LANGS,
    ui_chrome::{extra_key_touch, macro_icon, macro_touch, ChromeProps, CommandSink, UiCommand},
    Core, Shared,
};
use gpui::{prelude::FluentBuilder as _, *};

/// Кнопка строки или калькулятора.
#[derive(Clone, Copy, Debug)]
pub enum Tool {
    Calc(Press),
    /// Ответ калькулятора уходит в терминал.
    Answer,
    /// То же, что Enter: перевести или вставить перевод.
    Translate,
    /// Выбор языка открыт или закрыт.
    Languages,
    Language(&'static str),
    /// Черновик уходит в терминал.
    Send,
    /// Касание строки или пункт её меню.
    Edit(DraftCommand),
    /// Панелька показана или убрана.
    Dock,
    /// Макросы или клавиши сеткой на месте букв.
    Full,
}

pub fn act(core: &Shared, tool: Tool) {
    match tool {
        Tool::Translate => return talk::enter(core, &softkeys::language()),
        Tool::Calc(press) => lock(core).calc.press(press),
        Tool::Answer => {
            let mut c = lock(core);
            if let Some(text) = c.calc.result().ok().filter(|t| !t.is_empty()) {
                // Программам нужен обычный минус.
                talk::paste(&mut c, &text.replace('−', "-"));
            }
        }
        Tool::Languages => {
            let mut c = lock(core);
            c.talk.picking = !c.talk.picking;
        }
        Tool::Send => lock(core).submit_draft(),
        Tool::Edit(command) => lock(core).line_command(command),
        Tool::Dock => {
            let show = !lock(core).ui.keys_dock;
            // Открывается всегда на макросах: до них одно касание.
            softkeys::open(core, show.then_some(Tab::Macros));
            lock(core).ui.keys_dock = show;
        }
        Tool::Full => {
            let mut c = lock(core);
            c.dock_full = !c.dock_full;
        }
        Tool::Language(code) => {
            let mut c = lock(core);
            c.ui.translate_to = code.into();
            // Прежний перевод был на другой язык.
            (c.talk.picking, c.talk.state) = (false, State::Typing);
        }
    }
    lock(core).repaint();
}

/// Ряд вкладок и ряд под ним.
const TABS: f32 = 34.0;
const ROW: f32 = 40.0;

/// Высота панельки. Лёжа вкладки и содержимое стоят в одном ряду.
pub fn height(c: &Core, low: bool) -> f32 {
    match c.dock() {
        None => 0.0,
        Some(_) if low => 38.0,
        Some(Tab::Translate | Tab::Calc) => TABS + ROW * 2.0,
        Some(Tab::Macros | Tab::Keys) if c.dock_full => TABS,
        Some(_) => TABS + ROW,
    }
}

/// `None` — буквы остаются на месте.
pub fn instead_of_letters(core: &Shared, props: &ChromeProps, skin: &Skin, low: bool, on_cmd: &CommandSink) -> Option<AnyElement> {
    let high = softkeys::sizes(low).1;
    let (tab, second, radians) = {
        let c = lock(core);
        (c.dock().filter(|_| c.no_letters())?, c.calc.second, c.calc.radians)
    };
    let body = match tab {
        Tab::Macros => macros(props, skin, low, high, on_cmd),
        Tab::Keys => keys(props, skin, high, on_cmd),
        _ => calc(skin, second, radians, low, high * 4.0, on_cmd),
    };
    Some(div().w_full().h(px(high * 4.0)).flex_shrink_0().child(body).into_any_element())
}

/// Кнопка с вибрацией, рамку ей рисует `Skin::cap`.
fn button(id: impl Into<SharedString>, cmd: UiCommand, on_cmd: &CommandSink) -> Stateful<Div> {
    let (id, send) = (id.into(), on_cmd.clone());
    let button = div()
        .id(id.clone())
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .active(|s| s.opacity(0.72))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            haptic(0);
            send(cmd.clone(), window, cx);
        });
    #[cfg(test)]
    let button = button.child(crate::macro_ui::spot(id.into()));
    button
}

/// Текст в одну строку. Не помещается — виден конец, а не начало.
fn tail(text: String) -> Div {
    div().min_w(px(0.0)).overflow_hidden().flex().justify_end().child(div().flex_shrink_0().whitespace_nowrap().child(text))
}

/// Поле с набранным: касание ставит курсор, долгое нажатие выделяет.
fn typed(skin: &Skin, text: &str, sel: talk::Sel, hint: &'static str, on_cmd: &CommandSink) -> Div {
    let look = Look { id: "softdock-line", ink: skin.ink, accent: skin.accent.alpha(1.0), font: px(15.0), line: px(20.0), hint: Some((hint, skin.hint, px(12.0))) };
    let send = on_cmd.clone();
    let line = draft_field::line(text, sel, true, look, move |command, window, cx| send(UiCommand::Tool(Tool::Edit(command)), window, cx));
    #[cfg(test)]
    let line = div().size_full().child(line).child(crate::macro_ui::spot("softdock-line".into()));
    let field = div().relative().flex_1().min_w(px(0.0)).h_full().child(div().size_full().overflow_hidden().child(line));
    skin.cap(field, 0.4, Cap { back: skin.key, main: false, lit: false, down: false })
}

/// Содержимое вкладки: стоя у перевода и калькулятора два ряда, у остальных и лёжа один.
fn rows(core: &Shared, props: &ChromeProps, skin: &Skin, tab: Tab, low: bool, on_cmd: &CommandSink) -> (Div, Option<Div>) {
    let insert = |id: &'static str, text: &'static str, ready: bool, tool: Tool| {
        let ink = if ready { skin.main_ink() } else { skin.hint };
        let button = button(id, UiCommand::Tool(tool), on_cmd).h_full().px(px(12.0)).text_size(px(13.0)).text_color(ink).child(text);
        skin.cap(button, 0.9, Cap { back: if ready { skin.accent } else { skin.side }, main: ready, lit: false, down: false }).flex_shrink_0()
    };
    let field = |inside: AnyElement| {
        let field = div().relative().flex_1().min_w(px(0.0)).h_full().px(px(8.0)).flex().items_center().text_color(skin.ink).child(inside);
        skin.cap(field, 0.4, Cap { back: skin.key, main: false, lit: false, down: false })
    };
    let row = || div().w_full().flex_1().min_h(px(0.0)).flex().items_center().gap(px(6.0));
    match tab {
        Tab::Macros | Tab::Keys => (row().child(chips(props, skin, tab, on_cmd)), None),
        Tab::Text => {
            let (text, sel) = {
                let c = lock(core);
                (c.text_buf.clone(), c.text_sel)
            };
            let ready = !text.is_empty();
            let field = typed(skin, &text, sel, tr("Текст уйдёт в терминал по Enter", "Enter sends the text to the terminal"), on_cmd);
            (row().child(field).child(insert("softdock-send", tr("Отправить", "Send"), ready, Tool::Send)), None)
        }
        Tab::Calc => {
            let c = lock(core);
            let (text, result, hex) = (c.calc.text(), c.calc.result(), c.calc.hex());
            drop(c);
            let ready = result.as_ref().is_ok_and(|r| !r.is_empty());
            let answer = match result {
                Ok(text) if text.is_empty() => div(),
                Ok(text) => div().text_size(px(19.0)).text_color(skin.accent.alpha(1.0)).child(format!("= {text}")),
                Err(e) => div().text_size(px(13.0)).text_color(rgb(0xe5484d)).child(e),
            };
            let text = field(tail(if text.is_empty() { "0".into() } else { text }).flex_1().text_size(px(18.0)).into_any_element());
            let answer = answer.flex_shrink_0().whitespace_nowrap();
            let insert = insert("softpanel-answer", tr("Вставить", "Insert"), ready, Tool::Answer);
            if low {
                (row().child(text).child(answer).child(insert), None)
            } else {
                let hex = div().flex_1().min_w(px(0.0)).truncate().text_size(px(12.0)).text_color(skin.hint).children(hex);
                (row().child(text), Some(row().child(hex).child(answer).child(insert)))
            }
        }
        Tab::Translate => {
            let c = lock(core);
            let (t, to) = (c.talk.clone(), c.ui.translate_to.clone());
            drop(c);
            let (from, to) = talk::pair(&t.text, &softkeys::language(), &to);
            let short = |code: &str| code.split('-').next().unwrap_or(code).to_uppercase();
            let pair = button("softpanel-pair", UiCommand::Tool(Tool::Languages), on_cmd)
                .h_full()
                .px(px(10.0))
                .text_size(px(13.0))
                .text_color(if t.picking { skin.accent.alpha(1.0) } else { skin.ink })
                .child(format!("{} → {}", short(&from), short(&to)));
            let pair = skin.cap(pair, 0.1, Cap { back: skin.side, main: false, lit: t.picking, down: false }).flex_shrink_0();
            let typed = typed(skin, &t.text, t.sel, talk::hint(), on_cmd);
            let (done, failed) = (matches!(t.state, State::Done(_)), matches!(t.state, State::Failed(_)));
            let result = match t.state {
                State::Typing => div().text_color(skin.hint).child(tr("Enter отправит текст в MyMemory", "Enter sends the text to MyMemory")),
                State::Busy => div().text_color(skin.hint).child(tr("Перевожу…", "Translating…")),
                State::Failed(e) => div().text_color(rgb(0xe5484d)).line_height(px(14.0)).child(e),
                State::Done(text) => div().text_size(px(15.0)).text_color(skin.accent.alpha(1.0)).child(text),
            };
            let result = div()
                .id("softpanel-result")
                .flex_1()
                .min_w(px(0.0))
                .map(|d| if failed {
                    // Ошибку читают целиком, а не листают.
                    d.overflow_hidden().child(result.text_size(px(11.5)).line_clamp(2))
                } else {
                    d.overflow_x_scroll().restrict_scroll_to_axis().child(result.flex_shrink_0().whitespace_nowrap().when(!done, |d| d.text_size(px(12.5))))
                });
            let languages = t.picking.then(|| {
                let all = LANGS.iter().map(|(code, name)| {
                    let on = *code == to;
                    let chip = button(format!("softpanel-lang-{code}"), UiCommand::Tool(Tool::Language(code)), on_cmd)
                        .h(px(28.0))
                        .px(px(10.0))
                        .text_size(px(13.0))
                        .text_color(if on { skin.accent.alpha(1.0) } else { skin.ink })
                        .child(*name);
                    skin.cap(chip, 0.5, Cap { back: skin.side, main: false, lit: on, down: false }).flex_shrink_0()
                });
                div().id("softpanel-langs").flex_1().min_w(px(0.0)).h_full().overflow_x_scroll().restrict_scroll_to_axis().flex().items_center().gap(px(6.0)).px(px(3.0)).children(all)
            });
            let go = insert("softpanel-insert", if done { tr("Вставить", "Insert") } else { tr("Перевести", "Translate") }, done, Tool::Translate);
            match (low, languages) {
                (true, Some(languages)) => (row().child(pair).child(languages), None),
                (true, None) => (row().child(pair).child(typed).child(result).child(go), None),
                (false, Some(languages)) => (row().child(pair).child(typed), Some(row().child(languages))),
                (false, None) => (row().child(pair).child(typed), Some(row().child(result).child(go))),
            }
        }
    }
}

/// Макросы или клавиши в ряд: одно касание, листаются вбок.
fn chips(props: &ChromeProps, skin: &Skin, tab: Tab, on_cmd: &CommandSink) -> Div {
    let chip = |face: Stateful<Div>, id: String, x: f32, on: bool, main: bool| {
        #[cfg(test)]
        let face = face.child(crate::macro_ui::spot(id));
        #[cfg(not(test))]
        let _ = id;
        let face = face.h_full().min_w(px(38.0)).max_w(px(150.0)).px(px(11.0)).flex().items_center().justify_center().gap(px(5.0)).text_size(px(13.0));
        let back = if main { skin.accent } else { skin.key };
        skin.cap(face, x, Cap { back, main, lit: on, down: false }).flex_shrink_0()
    };
    // Свечение соседних чипов по ширине экрана, как у букв.
    let place = |i: usize| (0.08 + i as f32 * 0.22).min(0.8);
    let (id, all, side): (_, Vec<_>, _) = if tab == Tab::Keys {
        let all = props.extra_keys.iter().enumerate().flat_map(|(r, row)| row.iter().enumerate().map(move |(c, key)| (r, c, key)));
        let all = all.enumerate().map(|(i, (r, c, key))| {
            let on = key.active || key.locked;
            let face = extra_key_touch(r, c, key.popup_label.is_some(), on_cmd.clone())
                .text_color(if on { skin.accent.alpha(1.0) } else { skin.ink })
                .child(div().whitespace_nowrap().child(key.label.clone()));
            chip(face, format!("softdock-key-{r}-{c}"), place(i), on, false)
        });
        ("softdock-row-keys", all.collect(), vec![])
    } else {
        let all = props.macros.iter().enumerate().map(|(i, item)| {
            let ink = if item.active { skin.main_ink() } else { skin.ink };
            let face = macro_touch(i, item, on_cmd.clone())
                .text_color(ink)
                .children(macro_icon(item).map(|icon| div().flex_shrink_0().child(icon_control(icon, 13.0, if item.active { ink } else { skin.accent.alpha(1.0) }))))
                .child(div().min_w(px(0.0)).truncate().child(item.name.clone()));
            chip(face, format!("softdock-macro-{i}"), place(i), item.active, item.active)
        });
        ("softdock-row-macros", all.collect(), vec![Manage::Add, manage(props)])
    };
    let empty = (tab == Tab::Macros && all.is_empty()).then(|| div().text_size(px(12.5)).text_color(skin.hint).child(tr("Макросов пока нет, первый добавит «+»", "No macros yet, + adds the first one")));
    let side = side.into_iter().map(|what| skin.cap(what.button("softdock", skin, on_cmd).h_full().w(px(34.0)), 0.92, Cap { back: skin.side, main: false, lit: false, down: false }).flex_shrink_0());
    // У макросов и клавиш прокрутка своя.
    let scroll = div().id(id).flex_1().min_w(px(0.0)).h_full().overflow_x_scroll().restrict_scroll_to_axis().flex().items_center().gap(px(6.0)).px(px(2.0)).children(empty).children(all);
    div().flex_1().min_w(px(0.0)).h_full().flex().items_center().gap(px(6.0)).child(scroll).children(side)
}

/// Кнопки рядом с макросами.
#[derive(Clone, Copy)]
enum Manage {
    Add,
    Edit,
    Stop,
}
/// Пока макрос идёт, вместо правки стоит остановка.
fn manage(props: &ChromeProps) -> Manage {
    if props.macros.iter().any(|m| m.active) { Manage::Stop } else { Manage::Edit }
}
impl Manage {
    fn button(self, place: &str, skin: &Skin, on_cmd: &CommandSink) -> Stateful<Div> {
        let blue = skin.accent.alpha(1.0);
        let (id, icon, ink, cmd) = match self {
            Manage::Add => ("add", Control::Plus, blue, UiCommand::EditMacros(Edit::New)),
            Manage::Edit => ("edit", Control::Edit, blue, UiCommand::EditMacros(Edit::List)),
            Manage::Stop => ("stop", Control::Stop, rgb(0xe5484d).into(), UiCommand::StopMacros),
        };
        button(format!("{place}-{id}"), cmd, on_cmd).child(icon_control(icon, 17.0, ink))
    }
}

/// Панелька целиком. `None`, когда её убрали кнопкой на полоске.
pub fn dock(core: &Shared, props: &ChromeProps, skin: &Skin, low: bool, on_cmd: &CommandSink) -> Option<AnyElement> {
    let (tab, bare, all) = {
        let c = lock(core);
        (c.dock()?, c.no_letters(), height(&c, low))
    };
    let tabs = [
        (Tab::Macros, "softdock-macros", Some(Control::Macro), tr("Макросы", "Macros")),
        (Tab::Keys, "softdock-keys", Some(Control::Keys), tr("Клавиши", "Keys")),
        (Tab::Text, "softdock-text", Some(Control::Field), tr("Текст", "Text")),
        (Tab::Translate, "softdock-translate", None, tr("Перевод", "Translate")),
        (Tab::Calc, "softdock-calc", Some(Control::Calc), tr("Расчёт", "Calc")),
    ];
    let small = |id: &'static str, cmd: UiCommand| button(id, cmd, on_cmd).h_full().w(px(36.0)).flex_shrink_0().text_size(px(13.0)).text_color(skin.ink);
    let tabs = tabs.into_iter().map(|(t, id, icon, name)| {
        let on = t == tab;
        let ink = if on { skin.accent.alpha(1.0) } else { skin.ink };
        // Повторное касание открытой вкладки возвращает буквы.
        let back = on && (bare || matches!(t, Tab::Text | Tab::Translate));
        let face = small(id, UiCommand::KeysPanel((!back).then_some(t))).gap(px(5.0)).text_color(ink).map(|d| match icon {
            Some(icon) => d.child(icon_control(icon, 17.0, ink)),
            None => d.text_size(px(14.0)).child("Aя"),
        });
        // Лёжа место нужно содержимому, подпись там не помещается.
        let face = if on && !low { face.w_auto().px(px(10.0)).child(div().text_size(px(13.0)).child(name)) } else { face };
        face.when(on, |d| d.child(div().absolute().bottom_0().left(px(8.0)).right(px(8.0)).h(px(2.0)).rounded_full().bg(ink)))
    });
    let tabs = div().h_full().flex_shrink_0().flex().items_center().children(tabs);
    let full = matches!(tab, Tab::Macros | Tab::Keys) && !bare;
    let end = match () {
        _ if bare => Some(small("softdock-letters", UiCommand::KeysPanel(None)).child(softkeys::letters())),
        _ if full => Some(small("softdock-full", UiCommand::Tool(Tool::Full)).child(icon_control(Control::Fullscreen, 16.0, skin.ink))),
        _ => None,
    };
    let panel = div().id("softdock").w_full().h(px(all)).flex_shrink_0().occlude().px(px(2.0));
    // Развёрнутая сетка сама показывает всё, второй раз в ряду это не нужно.
    let inside = (!bare || tab == Tab::Calc).then(|| rows(core, props, skin, tab, low, on_cmd));
    if low {
        let split = div().w(px(1.0)).h(px(20.0)).mx(px(6.0)).flex_shrink_0().bg(skin.hint.alpha(0.4));
        let inside = div().flex_1().min_w(px(0.0)).h_full().py(px(4.0)).flex().children(inside.map(|i| i.0));
        return Some(panel.flex().items_center().child(tabs).child(split).child(inside).children(end).into_any_element());
    }
    let menu = small("softdock-menu", UiCommand::OpenContextMenu).child(icon_control(Control::Menu, 17.0, skin.ink));
    let head = div().w_full().h(px(TABS)).flex_shrink_0().flex().items_center().child(tabs).child(div().flex_1()).children(end).child(menu);
    let inside = inside.into_iter().flat_map(|(first, second)| [Some(first), second]).flatten().map(|row| div().w_full().h(px(ROW)).flex_shrink_0().px(px(3.0)).py(px(4.0)).flex().child(row));
    Some(panel.flex().flex_col().child(head).children(inside).into_any_element())
}

/// Место одной клавиши. Отступы те же, что у букв.
fn cell(high: f32, face: impl IntoElement) -> Div {
    div().h(px(high)).flex_shrink_0().px(px(2.4)).py(px(high * 0.08)).child(face)
}

fn macros(props: &ChromeProps, skin: &Skin, low: bool, high: f32, on_cmd: &CommandSink) -> AnyElement {
    let columns = if low { 5 } else { 3 };
    let wide = relative(1.0 / columns as f32);
    // Первая ячейка — добавить и править, пока макрос идёт — остановить.
    let manage = div().w(wide).flex_shrink_0().flex().children([Manage::Add, manage(props)].map(|what| {
        let face = what.button("softpanel", skin, on_cmd).size_full();
        cell(high, skin.cap(face, 0.16, Cap { back: skin.side, main: false, lit: false, down: false })).flex_1()
    }));
    let empty = props.macros.is_empty().then(|| {
        let text = tr("Макросов пока нет, первый добавит «+»", "No macros yet, + adds the first one");
        div().h(px(high)).flex().items_center().px(px(8.0)).text_size(px(13.0)).text_color(skin.hint).child(text)
    });
    let tile = |(i, item)| {
        let item: &crate::ui_chrome::UiMacroItem = item;
        let ink = if item.active { skin.main_ink() } else { skin.ink };
        let face = macro_touch(i, item, on_cmd.clone())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .px(px(6.0))
            .text_size(px(13.5))
            .text_color(ink)
            .children(macro_icon(item).map(|icon| div().flex_shrink_0().child(icon_control(icon, 14.0, if item.active { ink } else { skin.accent.alpha(1.0) }))))
            .child(div().min_w(px(0.0)).truncate().child(item.name.clone()));
        #[cfg(test)]
        let face = face.child(crate::macro_ui::spot(format!("softpanel-macro-{i}")));
        let back = if item.active { skin.accent } else { skin.key };
        let x = (((i + 1) % columns) as f32 + 0.5) / columns as f32;
        cell(high, skin.cap(face, x, Cap { back, main: item.active, lit: item.active, down: false })).w(wide)
    };
    div()
        .id("softpanel-macros")
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_wrap()
        .items_start()
        .content_start()
        .child(manage)
        .children(empty)
        .children(props.macros.iter().enumerate().map(tile))
        .into_any_element()
}

fn keys(props: &ChromeProps, skin: &Skin, high: f32, on_cmd: &CommandSink) -> AnyElement {
    // Рядов бывает больше четырёх, тогда они ниже обычных.
    let high = (high * 4.0 / props.extra_keys.len().max(1) as f32).min(high * 1.2);
    let rows = props.extra_keys.iter().enumerate().map(|(r, row)| {
        let count = row.len() as f32;
        div().w_full().flex().children(row.iter().enumerate().map(move |(c, key)| {
            let on = key.active || key.locked;
            let hint = key.popup_label.clone().map(|p| div().absolute().right(px(4.0)).top(px(1.0)).text_size(px(9.0)).text_color(skin.hint).child(p));
            let face = extra_key_touch(r, c, key.popup_label.is_some(), on_cmd.clone())
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(if on { skin.accent.alpha(1.0) } else { skin.ink })
                .child(div().min_w(px(0.0)).truncate().child(key.label.clone()))
                .children(hint)
                // Закреплённая подчёркнута, как на нижней панели.
                .when(key.locked, |d| d.child(div().absolute().bottom(px(3.0)).w(px(16.0)).h(px(2.0)).rounded_full().bg(skin.accent.alpha(1.0))));
            let cap = Cap { back: skin.key, main: false, lit: on, down: false };
            cell(high, skin.cap(face, (c as f32 + 0.5) / count, cap)).flex_1().min_w(px(0.0))
        }))
    });
    div().size_full().flex().flex_col().justify_center().children(rows).into_any_element()
}

/// Подпись, что набирает и то же самое после `2nd`.
type CalcKey = (&'static str, Press, Option<(&'static str, Press)>);

const fn put(label: &'static str) -> CalcKey {
    (label, Press::Put(label), None)
}
const fn call(label: &'static str, name: &'static str, other: &'static str, other_name: &'static str) -> CalcKey {
    (label, Press::Put(name), Some((other, Press::Put(other_name))))
}
const SIN: CalcKey = call("sin", "sin(", "sin⁻¹", "asin(");
const COS: CalcKey = call("cos", "cos(", "cos⁻¹", "acos(");
const TAN: CalcKey = call("tan", "tan(", "tan⁻¹", "atan(");
const LN: CalcKey = call("ln", "ln(", "eˣ", "e^(");
const LG: CalcKey = call("lg", "lg(", "10ˣ", "10^(");
const ROOT: CalcKey = call("√", "√(", "³√", "³√(");
const POWER: CalcKey = call("xʸ", "^", "ʸ√x", "^(1÷");
const FACT: CalcKey = call("n!", "!", "mod", " mod ");
const PI: CalcKey = call("π", "π", "sinh", "sinh(");
const E: CalcKey = call("e", "e", "cosh", "cosh(");
const SQUARE: CalcKey = call("x²", "^2", "tanh", "tanh(");
const INVERSE: CalcKey = call("x⁻¹", "^−1", "|x|", "abs(");
const PERCENT: CalcKey = call("%", "%", "log₂", "log₂(");
const SECOND: CalcKey = ("2nd", Press::Second, None);
const ANGLE: CalcKey = ("deg", Press::Angle, None);
const ANS: CalcKey = put("Ans");
const CLEAR: CalcKey = ("C", Press::Clear, None);
const BACK: CalcKey = ("⌫", Press::Back, None);
const EQUALS: CalcKey = ("=", Press::Equals, None);

/// Цифры справа, под большим пальцем.
const TALL: [[CalcKey; 9]; 4] = [
    [SIN, COS, TAN, put("("), put(")"), put("7"), put("8"), put("9"), put("÷")],
    [LN, LG, ROOT, POWER, FACT, put("4"), put("5"), put("6"), put("×")],
    [PI, E, SQUARE, INVERSE, PERCENT, put("1"), put("2"), put("3"), put("−")],
    [SECOND, ANGLE, ANS, CLEAR, BACK, put("0"), put("."), EQUALS, put("+")],
];
const WIDE: [[CalcKey; 12]; 3] = [
    [SIN, COS, TAN, LN, LG, put("("), put(")"), put("7"), put("8"), put("9"), put("÷"), BACK],
    [ROOT, POWER, SQUARE, INVERSE, FACT, PERCENT, ANS, put("4"), put("5"), put("6"), put("×"), CLEAR],
    [PI, E, SECOND, ANGLE, put("0"), put("."), put("1"), put("2"), put("3"), put("−"), put("+"), EQUALS],
];

fn calc(skin: &Skin, second: bool, radians: bool, low: bool, all: f32, on_cmd: &CommandSink) -> AnyElement {
    let rows: Vec<&[CalcKey]> = if low { WIDE.iter().map(|r| &r[..]).collect() } else { TALL.iter().map(|r| &r[..]).collect() };
    let high = all / rows.len() as f32;
    div()
        .size_full()
        .flex()
        .flex_col()
        .children(rows.into_iter().map(|row| {
            let count = row.len() as f32;
            div().w_full().flex().children(row.iter().enumerate().map(move |(i, &(name, first, other))| {
                let (label, press) = other.filter(|_| second).unwrap_or((name, first));
                let label = if press == Press::Angle && radians { "rad" } else { label };
                let digit = matches!(press, Press::Put(p) if p.starts_with(|c: char| c.is_ascii_digit() || c == '.') && p.len() == 1);
                let sign = matches!(label, "÷" | "×" | "−" | "+");
                let lit = second && press == Press::Second;
                let ink = match press {
                    Press::Equals => skin.main_ink(),
                    _ if sign || lit => skin.accent.alpha(1.0),
                    _ => skin.ink,
                };
                let size = if digit || sign || press == Press::Equals { 19.0 } else if label.chars().count() > 3 { 11.5 } else { 14.0 };
                let face = button(format!("calc-{name}"), UiCommand::Tool(Tool::Calc(press)), on_cmd).size_full().text_size(px(size)).text_color(ink).map(|d| match press {
                    Press::Back => d.child(icon_control(Control::Backspace, 18.0, ink)),
                    _ => d.child(label),
                });
                let back = if press == Press::Equals { skin.accent } else if digit { skin.key } else { skin.side };
                let face = skin.cap(face, (i as f32 + 0.5) / count, Cap { back, main: press == Press::Equals, lit, down: false });
                cell(high, face).flex_1().min_w(px(0.0))
            }))
        }))
        .into_any_element()
}

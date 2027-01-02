//! Два невидимых поля ввода, в которые печатает клавиатура Android.
//!
//! Поле терминала опустошается сразу: набранное уходит программе. В поле черновика живёт весь
//! текст, чтобы клавиатура видела слово целиком и могла предлагать и исправлять.
use crate::{
    java::{self, lock, text, Activity, EditText, Editor, EditorInfo, InputConnection, InputMethodManager, KeyEvent, LayoutParams},
    keys::{BACKSPACE, DOWN, ENTER, FORWARD_DELETE, NUMPAD_ENTER},
    ImeEvent,
};
use jni::{
    errors::Result,
    objects::{JCharSequence, JObject, JString},
    refs::{Global, Reference},
    Env,
};
use std::sync::{Arc, Mutex};

/// Кому предназначен текст поля: черновику или редактору макросов (числа больше).
pub const DRAFT: i32 = 1;

const TEXT: i32 = 1;
const AUTO_CORRECT: i32 = 1 << 15;
const MULTI_LINE: i32 = 1 << 17;
const NO_SUGGESTIONS: i32 = 1 << 19;
const NO_EXTRACT_UI: i32 = 1 << 28;
const ACTION_NONE: i32 = 1;
const ACTION_SEND: i32 = 4;
const ACTION_DONE: i32 = 6;
const GONE: i32 = 8;
/// Больше за раз не стирает ни одна клавиатура.
const MAX_DELETE: i32 = 4096;

type Field = Arc<Global<Editor<'static>>>;

#[derive(Default)]
struct State {
    terminal: Option<Field>,
    draft: Option<Field>,
    /// Печатают в черновик, а не в терминал.
    editing: bool,
    token: i32,
    multiline: bool,
    /// Текст меняем мы сами, сообщать о нём не нужно.
    replacing: bool,
    /// Последнее, что известно приложению о черновике: текст и выделение.
    known: String,
    selection: [usize; 2],
}

/// Только главный поток. На время вызовов Android не держится: они сами присылают события.
static STATE: Mutex<State> = Mutex::new(State {
    terminal: None,
    draft: None,
    editing: false,
    token: DRAFT,
    multiline: false,
    replacing: false,
    known: String::new(),
    selection: [0; 2],
});

pub enum Keyboard {
    Show,
    Hide,
    /// Приложение само изменило текст, недописанное слово больше не нужно.
    Reset,
}

/// Поля принадлежали прошлому окну.
pub fn forget() {
    *lock(&STATE) = State { token: DRAFT, ..State::default() };
}

fn input_manager<'a>(env: &mut Env<'a>, act: &Activity) -> Result<InputMethodManager<'a>> {
    java::service::<InputMethodManager>(env, &act.as_context(), "input_method")
}

/// Настраивает новое поле и запоминает его: `Some(multiline)` — черновик, `None` — поле терминала.
pub fn adopt(env: &mut Env, editor: &Editor, draft: Option<bool>) -> Result<Field> {
    let view = editor.as_view();
    // Без этих трёх флагов поле не получает фокус и клавиатура его не обслуживает.
    view.set_focusable(env, true)?;
    view.set_focusable_in_touch_mode(env, true)?;
    view.set_clickable(env, true)?;
    view.set_important_for_autofill(env, 2)?;
    view.set_alpha(env, 0.0)?;
    view.set_padding(env, 0, 0, 0, 0)?;
    match draft {
        Some(multiline) => configure(env, editor, multiline)?,
        None => {
            editor.as_text().set_input_type(env, TEXT | MULTI_LINE | NO_SUGGESTIONS)?;
            editor.as_text().set_ime_options(env, NO_EXTRACT_UI)?;
        }
    }
    // Без этого поле молчит о правках с настоящей клавиатуры, пока не подключится экранная.
    let info = EditorInfo::new(env)?;
    view.on_create_input_connection(env, info)?;
    let field = Arc::new(env.new_global_ref(editor)?);
    let mut state = lock(&STATE);
    match draft {
        Some(multiline) => (state.draft, state.multiline) = (Some(field.clone()), multiline),
        None => state.terminal = Some(field.clone()),
    }
    Ok(field)
}

fn create(env: &mut Env, act: &Activity, draft: Option<bool>) -> Result<Field> {
    let editor = Editor::new(env, act.as_context())?;
    let field = adopt(env, &editor, draft)?;
    let size = LayoutParams::new(env, 1, 1)?;
    act.add_content_view(env, editor.as_view(), size)?;
    Ok(field)
}

/// Одна строка с подсказками и кнопкой «Отправить» или много строк кода без подсказок.
fn configure(env: &mut Env, editor: &Editor, multiline: bool) -> Result<()> {
    let field = editor.as_text();
    field.set_single_line(env, !multiline)?;
    field.set_input_type(env, TEXT | if multiline { MULTI_LINE | NO_SUGGESTIONS } else { AUTO_CORRECT })?;
    field.set_ime_options(env, NO_EXTRACT_UI | if multiline { ACTION_NONE } else { ACTION_SEND })
}

fn contents(env: &mut Env, editor: &Editor) -> Result<String> {
    let value = env.as_cast::<EditText>(editor)?.get_text(env)?;
    Ok(text(env, &value)?.unwrap_or_default())
}

fn clear(env: &mut Env, editor: &Editor) -> Result<()> {
    env.as_cast::<EditText>(editor)?.get_text(env)?.clear(env)
}

/// Записывает текст, а с `view` ещё и меняет вид поля: это тоже может переписать текст.
fn replace(env: &mut Env, act: &Activity, editor: &Editor, value: &str, view: Option<bool>) -> Result<()> {
    lock(&STATE).replacing = true;
    let done = (|| {
        if let Some(multiline) = view {
            configure(env, editor, multiline)?;
        }
        let string = JString::new(env, value)?;
        editor.as_text().set_text(env, env.as_cast::<JCharSequence>(&string)?)?;
        let end = editor.as_text().length(env)?;
        env.as_cast::<EditText>(editor)?.set_selection(env, end)?;
        if editor.as_view().has_focus(env)? {
            input_manager(env, act)?.restart_input(env, editor.as_view())?;
        }
        Ok(())
    })();
    let mut state = lock(&STATE);
    state.replacing = false;
    state.known = value.to_string();
    state.selection = [value.encode_utf16().count(); 2];
    done
}

/// Выбирает, куда идёт набранное: в черновик или в терминал.
pub fn type_into(draft: bool, token: i32) {
    let mut state = lock(&STATE);
    (state.editing, state.token) = (draft, token);
}

/// Заменяет текст черновика. `None` возвращает ввод терминалу. Вызывается при смене поля
/// и правках кнопками: эхо каждой буквы сбивало бы подсказки клавиатуры.
pub fn set(env: &mut Env, act: &Activity, value: Option<&str>, token: i32, multiline: bool) -> Result<()> {
    type_into(value.is_some(), token);
    let old = {
        let state = lock(&STATE);
        state.draft.clone().map(|field| (field, state.multiline))
    };
    let Some(value) = value else {
        if let Some((field, _)) = old {
            field.as_view().clear_focus(env)?;
            field.as_view().set_visibility(env, GONE)?;
        }
        return Ok(());
    };
    let (field, view) = match old {
        Some((field, was)) => (field, (was != multiline).then_some(multiline)),
        None => (create(env, act, Some(multiline))?, None),
    };
    lock(&STATE).multiline = multiline;
    field.as_view().set_visibility(env, 0)?;
    replace(env, act, &field, value, view)?;
    field.as_view().request_focus(env)?;
    Ok(())
}

/// Пара `\r\n` в поле занимает два места, а в черновике это один пробел (`one_line`).
fn shown_place(raw: &str, at: usize) -> usize {
    let units: Vec<u16> = raw.encode_utf16().take(at).collect();
    units.len() - units.windows(2).filter(|w| *w == [13, 10]).count()
}

fn raw_place(raw: &str, at: usize) -> usize {
    let mut left = at;
    let mut units = raw.encode_utf16().peekable();
    let mut place = 0;
    while left > 0 {
        let Some(unit) = units.next() else { break };
        place += 1;
        left -= 1;
        if unit == 13 && units.next_if_eq(&10).is_some() {
            place += 1;
        }
    }
    place
}

/// Начало и конец выделения по порядку: тянуть его можно и влево.
fn selection(env: &mut Env, editor: &Editor) -> Result<[usize; 2]> {
    let field = editor.as_text();
    let (a, b) = (field.get_selection_start(env)?.max(0), field.get_selection_end(env)?.max(0));
    Ok([a.min(b) as usize, a.max(b) as usize])
}

/// Ставит курсор или выделяет часть черновика.
pub fn select(env: &mut Env, start: usize, end: usize) -> Result<()> {
    let Some(field) = focused_draft(env)? else { return Ok(()) };
    let text = field.as_text();
    let (start, end) = {
        let raw = contents(env, &field)?;
        (raw_place(&raw, start) as i32, raw_place(&raw, end) as i32)
    };
    // Клавиатура узнаёт о новом месте курсора в конце пачки правок.
    text.begin_batch_edit(env)?;
    let done = env
        .as_cast::<EditText>(&**field)
        .and_then(|edit| edit.set_selection_range(env, start, end));
    text.end_batch_edit(env)?;
    done
}

/// Вырезать, копировать, вставить, выделить всё: это поле Android умеет само.
pub fn menu(env: &mut Env, item: i32) -> Result<()> {
    let Some(field) = focused_draft(env)? else { return Ok(()) };
    field.as_text().on_text_context_menu_item(env, item).map(drop)
}

/// Показывает и прячет экранную клавиатуру.
pub fn keyboard(env: &mut Env, act: &Activity, request: Keyboard) -> Result<()> {
    let (terminal, draft, editing) = {
        let state = lock(&STATE);
        (state.terminal.clone(), state.draft.clone(), state.editing)
    };
    let manager = input_manager(env, act)?;
    if let Some(field) = &terminal {
        clear(env, field)?;
    }
    match request {
        Keyboard::Show => {
            let field = match (draft.filter(|_| editing), &terminal) {
                (Some(field), _) => field,
                (None, Some(field)) => field.clone(),
                (None, None) => create(env, act, None)?,
            };
            field.as_view().request_focus(env)?;
            if !editing {
                manager.restart_input(env, field.as_view())?;
            }
            // Ноль — просьба самого пользователя. Неявную (1) Android вправе пропустить, например с подключённой клавиатурой.
            manager.show_soft_input(env, field.as_view(), 0)?;
        }
        Keyboard::Hide => {
            if let Some(field) = terminal.as_ref().or(draft.as_ref()) {
                let token = field.as_view().get_window_token(env)?;
                manager.hide_soft_input_from_window(env, token, 0)?;
            }
            if let Some(field) = terminal {
                field.as_view().clear_focus(env)?;
            }
        }
        Keyboard::Reset => {
            if let Some(field) = terminal {
                manager.restart_input(env, field.as_view())?;
            }
        }
    }
    Ok(())
}

/// Черновик, если печатают в него.
pub fn focused_draft(env: &mut Env) -> Result<Option<Field>> {
    let field = Some(lock(&STATE)).filter(|s| s.editing).and_then(|s| s.draft.clone());
    Ok(match field {
        Some(field) if field.as_view().has_focus(env)? => Some(field),
        _ => None,
    })
}

/// Перевод строки отправил бы команду, а вставка из буфера может содержать несколько строк.
fn one_line(text: String) -> String {
    if text.contains(['\n', '\r']) { text.replace("\r\n", " ").replace(['\r', '\n'], " ") } else { text }
}

fn send_draft(env: &mut Env, act: Option<&Activity>, editor: &Editor) -> Result<()> {
    let text = one_line(contents(env, editor)?);
    crate::commit(ImeEvent::SendDraft(text));
    match act {
        Some(act) => replace(env, act, editor, "", None),
        None => Ok(()),
    }
}

/// События полей. `true`, если Android больше ничего делать не должен.
pub fn event(env: &mut Env, act: Option<&Activity>, name: &str, this: &JObject, arg: &JObject, number: i32) -> Result<bool> {
    let (editing, token, multiline, replacing, draft) = {
        let s = lock(&STATE);
        (s.editing, s.token, s.multiline, s.replacing, s.draft.clone())
    };
    let is_draft = match &draft {
        Some(field) => env.is_same_object(&**field, this)?,
        None => false,
    };
    let editor = env.as_cast::<Editor>(this)?;
    let key = |env: &mut Env| -> Result<(i32, bool)> {
        let key = env.as_cast::<KeyEvent>(arg)?;
        Ok((key.get_key_code(env)?, key.get_action(env)? == DOWN))
    };
    if is_draft {
        return match name {
            "edited" | "selected" if editing && !replacing => {
                let mut text = contents(env, &editor)?;
                let mut place = selection(env, &editor)?;
                if !multiline {
                    if text.contains('\r') {
                        place = place.map(|at| shown_place(&text, at));
                    }
                    text = one_line(text);
                }
                let (changed, moved) = {
                    let mut state = lock(&STATE);
                    let changed = state.known != text;
                    // Посреди правки: о ней сообщит «edited».
                    if changed && name == "selected" {
                        return Ok(false);
                    }
                    if changed {
                        state.known.clone_from(&text);
                    }
                    (changed, std::mem::replace(&mut state.selection, place) != place)
                };
                if token == DRAFT && (changed || moved) {
                    crate::commit(ImeEvent::Draft(text, place));
                } else if changed || moved {
                    crate::commit(ImeEvent::Macro(token, text, place));
                }
                Ok(false)
            }
            // Обычный путь идёт через окно, где клавишу перехватит терминал.
            "ime key" if matches!(key(env)?.0, BACKSPACE | FORWARD_DELETE) => {
                editor.as_view().dispatch_key_event(env, env.as_cast::<KeyEvent>(arg)?)?;
                Ok(true)
            }
            "ime action" if token == DRAFT => {
                if editing && number == ACTION_SEND {
                    send_draft(env, act, &editor)?;
                }
                Ok(true)
            }
            "editor key" if token == DRAFT => {
                let (code, down) = key(env)?;
                let event = env.as_cast::<KeyEvent>(arg)?;
                if !matches!(code, ENTER | NUMPAD_ENTER) || !event.has_no_modifiers(env)? {
                    return Ok(false);
                }
                if editing && down && event.get_repeat_count(env)? == 0 {
                    send_draft(env, act, &editor)?;
                }
                Ok(true)
            }
            _ => Ok(false),
        };
    }

    // Программе уходит только готовый текст; `end` дописывает к нему клавишу.
    let flush = |env: &mut Env, end: &str| -> Result<()> {
        let value = env.as_cast::<EditText>(&*editor)?.get_text(env)?;
        let mut text = text(env, &value)?.unwrap_or_default();
        if !text.is_empty() {
            value.clear(env)?;
        }
        text.push_str(end);
        if !editing && !text.is_empty() {
            crate::commit(ImeEvent::Direct(text));
        }
        Ok(())
    };
    Ok(match name {
        "edited" => {
            let value = env.as_cast::<EditText>(&*editor)?.get_text(env)?;
            if !value.is_null() && InputConnection::get_composing_span_start(env, value.as_spannable())? < 0 {
                flush(env, "")?;
            }
            false
        }
        "ime action" => {
            flush(env, if number == ACTION_DONE { "" } else { "\n" })?;
            true
        }
        "ime delete" if editor.as_text().length(env)? == 0 => {
            flush(env, &"\x7f".repeat(number.clamp(0, MAX_DELETE) as usize))?;
            true
        }
        "ime key" => match key(env)? {
            (ENTER, down) => {
                if down {
                    flush(env, "\n")?;
                }
                true
            }
            (BACKSPACE, _) => {
                editor.as_view().dispatch_key_event(env, env.as_cast::<KeyEvent>(arg)?)?;
                true
            }
            _ => false,
        },
        "editor key" => match key(env)? {
            (BACKSPACE, down) if editor.as_text().length(env)? == 0 => {
                if down {
                    flush(env, "\x7f")?;
                }
                true
            }
            _ => false,
        },
        _ => false,
    })
}

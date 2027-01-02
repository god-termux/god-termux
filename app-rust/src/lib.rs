//! Корень приложения: сеансы, состояние интерфейса и сборка GPUI-вида из модулей
//! `renderer` (терминал и жесты), `ui_chrome` (шторка, тулбар, меню), `session`, `config`.

#[macro_use]
mod i18n;
mod android;
mod api;
mod bootstrap;
mod config;
mod fastcard;
mod icons;
mod editor;
mod gpu_driver;
mod intake;
mod java;
mod jni_bridge;
mod keys;
mod service;
mod keymap;
mod layouts;
mod line_cache;
mod packages;
mod macros;
mod mods;
mod macro_player;
mod caret;
mod draft_field;
use draft_field::DraftCommand;
mod macro_editor;
mod macro_ui;
mod news_view;
mod pages;
mod platform_wrap;
mod prof;
mod paths;
mod pty;
mod radial;
mod rakit_page;
mod rakit_view;
#[cfg(test)]
mod rakit_test;
mod renderer;
mod session;
mod split;
mod split_ui;
mod highlight;
mod state;
mod suggest;
#[cfg(test)]
mod back_test;
#[cfg(test)]
mod macro_test;
#[cfg(test)]
mod mouse_test;
#[cfg(test)]
mod split_test;
mod theme;
mod translate;
mod ui_chrome;
mod update;
mod snow;
mod form;
mod softkeys;
mod softpanel;
mod talk;
mod calc;
mod wayland;
mod web;
mod widget_view;
mod widgets;
mod wifi_adb;

use i18n::tr;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gpui::{
    div, prelude::*, px, rgb, App, Application, Context, IntoElement, Render, Window, WindowOptions,
};
use gpui_mobile::android::jni;

use config::{BellMode, TermuxConfig};
use macro_player::Trigger;
use jni_bridge::{commit, event as on_event, ImeEvent};
use keymap::{encode_key_combo, encode_named_key, encode_text_input, KeyOutput, ModState, ModifiersState};
use renderer::{CanvasAction, RendererCache, SessionSnapshotTarget, TerminalPaintInput};
use session::SessionManager;
use split::{PaneDir, PaneManager, SplitNode, SplitOrientation, SplitRect, MAX_PANES};
use split_ui::{
    render_split_workspace, PaneDragState, PaneRenderSpec, SplitAction, SplitSink,
    SplitWorkspaceProps,
};
use pages::{PageCmd, PageData, PageEffect, PageSink};
use radial::{render_radial, RadialState};
use theme::ThemePalette;
use ui_chrome::{
    render_drawer, render_drawer_handle, render_window_handle, render_modal, render_selection_bar, render_show_strip, render_toolbar,
    ChromeProps, CommandSink, ModalState, ToolbarPage, UiCommand, UiExtraKey, UiMacroItem,
};

/// Куда направлять текст, пришедший из IME.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Terminal,
    TextInput,
    Rename,
    Macro,
    Field,
}

/// Куда печатает своя клавиатура.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Typing {
    Terminal,
    /// Поле приложения, см. `form`.
    Form,
}

/// Общее состояние, доступное из потоков PTY, JNI и главного потока GPUI.
struct Core {
    sessions: SessionManager,
    panes: Option<PaneManager>,
    split_bounds: Arc<Mutex<SplitRect>>,
    config: TermuxConfig,
    /// Переводчик и калькулятор своей клавиатуры.
    talk: talk::Talk,
    calc: calc::Calc,
    /// Вкладка панельки над клавиатурой и развёрнута ли она на место букв.
    dock_tab: softkeys::Tab,
    dock_full: bool,
    player: macro_player::Player,
    editor: Option<macro_editor::Editor>,
    mods: ModifiersState,
    last_tap: [u64; 4],
    repaint: async_channel::Sender<()>,
    home: PathBuf,
    route: Route,
    /// Клавиши, зажатые в окнах: код от ядра и окно.
    window_keys: Vec<(u32, wayland::WindowId)>,
    text_buf: String,
    /// Выделение в черновике, байты. Одинаковые концы — курсор.
    text_sel: (usize, usize),
    text_menu: bool,
    rename: form::Line,
    rename_id: u64,
    /// В поле приложения нажали Enter. Что он значит, решает [`Root::finish_form`].
    form_done: bool,
    wake_lock: bool,
    quit: bool,
    pages: PageData,
    ui: state::Ui,
    /// Окно программы развёрнуто на весь экран. В терминале не действует.
    fullscreen: bool,
    saved: Option<state::State>,
    /// Пришёл текст из «Поделиться» или просьба перечитать настройки.
    shared: bool,
    reload: bool,
    /// Нажата системная «Назад». Что закрыть, решает [`Root::back`].
    back: bool,
    /// Новая сборка, о которой ещё не спросили.
    offer: Option<update::News>,
    /// Моды: какие стоят, какие работают.
    mod_host: mods::Slot,
}

type Shared = Arc<Mutex<Core>>;

/// Состояние одно на весь процесс. Android уничтожает окно, когда приложение смахивают
/// из недавних, а служба и сеансы живут дальше, и следующее окно показывает их же.
static CORE: std::sync::OnceLock<Shared> = std::sync::OnceLock::new();

fn lock(core: &Shared) -> MutexGuard<'_, Core> {
    let _p = prof::scope("lock.core");
    core.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Core {
    fn repaint(&self) {
        let _ = self.repaint.try_send(());
        self.mod_host.poke();
    }

    /// Готовит состояние прошлого окна к новому.
    fn reopen(&mut self, repaint: async_channel::Sender<()>) {
        self.repaint = repaint;
        self.player.stop();
        self.route = Route::Terminal;
        if let Some(id) = self.active_window().filter(|_| self.fullscreen) {
            wayland::send(wayland::Command::Fullscreen(id, false));
        }
        (self.editor, self.back, self.fullscreen) = (None, false, false);
        (self.pages, self.mods) = (PageData::default(), ModifiersState::default());
        self.shared = true;
        // После «Выхода» процесс мог не успеть завершиться.
        if std::mem::take(&mut self.quit) || self.sessions.is_empty() {
            self.sessions.clear();
            (self.panes, self.saved, self.wake_lock) = (None, None, false);
            self.config = TermuxConfig::load();
            self.ui = state::State::load().ui;
        }
    }

    fn app_cursor(&self) -> bool {
        self.sessions
            .active()
            .is_some_and(|s| s.parser.screen().application_cursor())
    }

    /// Записывает вид приложения, если он изменился. Сеансы не сохраняются: каждый запуск
    /// начинается с одного нового, как в Termux.
    fn save_state(&mut self) {
        // Тесты не должны менять настройки телефона, на котором запущены.
        let state = state::State { ui: self.ui.clone() };
        if cfg!(test) || self.saved.as_ref() == Some(&state) {
            return;
        }
        match state.save() {
            Ok(()) => self.saved = Some(state),
            Err(e) => log::error!("god-ui.json: {e}"),
        }
    }

    fn notify_service(&self) {
        jni_bridge::update_service_notification(self.sessions.len(), self.wake_lock);
    }

    /// Отправляет байты активному сеансу. Если процесс завершён, Enter закрывает сеанс.
    fn send_input(&mut self, bytes: &[u8]) {
        let Some(s) = self.sessions.active_mut() else {
            return;
        };
        if !s.running {
            if bytes.contains(&b'\r') {
                let idx = self.sessions.active_index();
                let closed_id = self.sessions.get(idx).map(|s| s.id);
                self.sessions.close_at(idx);
                self.after_close(closed_id);
            }
            return;
        }
        // Печатают на телефоне: терминал снова шириной с его экран.
        s.held = None;
        s.send_bytes(bytes);
        self.repaint();
    }

    fn after_close(&mut self, closed_session_id: Option<u64>) {
        if let Some(id) = closed_session_id { self.player.closed(id); }
        let next = self.sessions.active().map(|s| s.id);
        if let (Some(cid), Some(next), Some(panes)) = (closed_session_id, next, self.panes.as_mut()) {
            if let Some(focused_sid) = panes.on_session_closed(cid, next) {
                self.sessions.switch_to_id(focused_sid);
            }
        }
        self.notify_service();
        if self.sessions.is_empty() {
            self.quit = true;
            jni_bridge::request_shutdown();
        }
        self.repaint();
    }

    fn split_target(&self, pane_id: u32) -> Option<&PaneManager> {
        self.panes.as_ref().filter(|p| {
            !self.config.split_screen_disabled
                && p.count() < MAX_PANES
                && p.session_of(pane_id).is_some()
        })
    }

    fn focus_pane(&mut self, pane_id: u32) {
        if let Some(sid) = self.panes.as_mut().and_then(|p| p.focus(pane_id)) {
            self.sessions.switch_to_id(sid);
            self.repaint();
        }
    }

    fn submit_draft(&mut self) {
        // Как в Termux: текст уходит как есть, а пустое поле отправляет Enter.
        let mut out = std::mem::take(&mut self.text_buf).into_bytes();
        (self.text_sel, self.text_menu) = ((0, 0), false);
        if out.is_empty() {
            out.push(b'\r');
        }
        self.send_input(&out);
    }

    fn ime_event(&mut self, event: ImeEvent) {
        // Old input connections can finish composing after a page change.
        // Never route a late draft into the shell, or a raw commit into a draft.
        match event {
            ImeEvent::Macro(token, text, place) if self.route == Route::Macro => {
                if let Some(editor) = &mut self.editor { editor.input(token, text, Some(place)); }
                self.repaint();
            }
            ImeEvent::Direct(text) if !matches!(self.route, Route::TextInput | Route::Macro) => self.commit_text(&text),
            ImeEvent::Draft(text, [start, end]) if self.route == Route::TextInput => {
                self.text_menu &= self.text_buf == text;
                self.text_sel = (draft_field::to_bytes(&text, start), draft_field::to_bytes(&text, end));
                self.text_buf = text;
                self.repaint();
            }
            ImeEvent::SendDraft(text) if self.route == Route::TextInput => {
                self.text_buf = text;
                self.submit_draft();
            }
            _ => {}
        }
    }

    /// Текст из IME или с экранной клавиатуры с учётом Ctrl/Alt/Fn.
    fn commit_text(&mut self, text: &str) {
    let _p = prof::scope("core.commit");
        match self.route {
            Route::Macro | Route::Rename | Route::Field => self.form_type(text),
            Route::TextInput => {
                for ch in text.chars() {
                    match ch {
                        '\u{7f}' | '\u{8}' => {
                            self.text_buf.pop();
                        }
                        '\n' | '\r' => {
                            self.submit_draft();
                        }
                        c => self.text_buf.push(c),
                    }
                }
                self.text_sel = (self.text_buf.len(), self.text_buf.len());
                self.repaint();
            }
            Route::Terminal => {
                let app = self.app_cursor();
                let mut mods = self.mods;
                let out = encode_text_input(text, &mut mods, app);
                self.mods = mods;
                self.run_output(out);
            }
        }
    }

    fn run_output(&mut self, out: KeyOutput) {
        match out {
            KeyOutput::Bytes(b) => self.send_input(&b),
            KeyOutput::Paste => self.paste_clipboard(),
            _ => self.repaint(),
        }
    }

    fn apply_rename(&mut self) {
        let name = self.rename.text.trim().to_string();
        if let Some(s) = self.sessions.by_id_mut(self.rename_id) {
            s.custom_name = if name.is_empty() { None } else { Some(name) };
        }
        self.route = Route::Terminal;
        self.repaint();
    }

    fn paste_clipboard(&mut self) {
        let text = crate::android::get_clipboard();
        if let Some(s) = self.sessions.active_mut() {
            s.paste_text(&text);
        }
        self.repaint();
    }

    fn copy_selection(&mut self) {
        if let Some(s) = self.sessions.active_mut() {
            let text = s.selected_text();
            if !text.is_empty() {
                crate::android::set_clipboard(&text);
            }
            s.selection = None;
        }
        self.repaint();
    }

    /// Аппаратная клавиатура: `(keyCode, unicode, ctrl, alt, shift)`.
    /// Кнопки макросов для того, что сейчас открыто: окна или терминала.
    fn macros(&self) -> &Arc<macros::Book> {
        if self.active_window().is_some() { &self.config.window_macros } else { &self.config.macros }
    }

    fn set_macros(&mut self, windows: bool, book: macros::Book) {
        let slot = if windows { &mut self.config.window_macros } else { &mut self.config.macros };
        *slot = book.into();
    }

    fn hardware_key(&mut self, key: &keys::Key) -> bool {
        let keys::Key { code, unicode, ctrl, alt, shift, .. } = *key;
    let _p = prof::scope("core.hwkey");
        // Меню и панели знает только главный поток, поэтому «Назад» разбирает он.
        if code == 4 {
            self.back = true;
            self.repaint();
            return true;
        }
        if self.pages.kind == Some(pages::PageKind::Rakit) {
            self.repaint();
            return rakit_page::hardware_key(code, unicode, ctrl, shift);
        }
        let mut mods: ModifiersState = self.mods;
        if ctrl && mods.ctrl == ModState::Off {
            mods.ctrl = ModState::OneShot;
        }
        if alt && mods.alt == ModState::Off {
            mods.alt = ModState::OneShot;
        }
        if shift && mods.shift == ModState::Off {
            mods.shift = ModState::OneShot;
        }
        let app = self.app_cursor();
        let name = match code {
            19 => Some("UP"),
            20 => Some("DOWN"),
            21 => Some("LEFT"),
            22 => Some("RIGHT"),
            61 => Some("TAB"),
            111 => Some("ESC"),
            92 => Some("PGUP"),
            93 => Some("PGDN"),
            122 => Some("HOME"),
            123 => Some("END"),
            112 => Some("DEL"),
            124 => Some("INS"),
            131..=142 => Some(["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"]
                [(code - 131) as usize]),
            _ => None,
        };
        // Открыты страница, имя сеанса или редактор: клавиши правят поле, в терминал под ними они не идут.
        if matches!(self.route, Route::Field | Route::Rename | Route::Macro) && (name.is_some() || ctrl || alt || code == 124) {
            use draft_field::{COPY, CUT, PASTE, SELECT_ALL};
            // Буквы A, C, V, X.
            let item = match code {
                124 if shift => Some(PASTE),
                29 if ctrl => Some(SELECT_ALL),
                31 if ctrl => Some(COPY),
                50 if ctrl => Some(PASTE),
                52 if ctrl => Some(CUT),
                _ => None,
            };
            if self.in_form() {
                match (item, name) {
                    (Some(item), _) => self.form_shortcut(item),
                    (None, Some(name)) => self.form_walk(name, shift),
                    _ => {}
                }
            }
            return true;
        }
        if code == 124 && shift {
            self.paste_clipboard();
            return true;
        }
        // god-termux: при нескольких сплит-панелях Ctrl+Alt+стрелки переводят фокус между панелями.
        if ctrl && alt && !shift {
            let dir = match code {
                19 => Some(PaneDir::Up),
                20 => Some(PaneDir::Down),
                21 => Some(PaneDir::Left),
                22 => Some(PaneDir::Right),
                _ => None,
            };
            if let Some(dir) = dir {
                let bounds = self
                    .split_bounds
                    .lock()
                    .map(|b| SplitRect::new(0.0, 0.0, b.w, b.h))
                    .unwrap_or_else(|_| SplitRect::new(0.0, 0.0, 360.0, 640.0));
                if let Some(panes) = self.panes.as_mut() {
                    if panes.is_multi() {
                        let (rects, _) = panes.layout(bounds);
                        if let Some(sid) = panes.focus_neighbor(&rects, dir) {
                            self.sessions.switch_to_id(sid);
                            self.repaint();
                            return true;
                        }
                    }
                }
            }
        }
        // Ctrl+С на русской раскладке — та же клавиша, что и Ctrl+C.
        let latin = (29..=54).contains(&code).then(|| (b'a' + (code - 29) as u8) as char);
        let ch = key.typed().map(|c| if (ctrl || alt) && !c.is_ascii() { latin.unwrap_or(c) } else { c });
        if name.is_none() && !ctrl && !alt {
            match (code, ch) {
                (keys::ENTER | keys::NUMPAD_ENTER, _) if !shift => self.commit_text("\n"),
                (keys::BACKSPACE, _) => self.commit_text("\x7f"),
                (_, Some(ch)) => self.commit_text(ch.encode_utf8(&mut [0; 4])),
                _ => return false,
            }
            return true;
        }
        // У терминала Ctrl+Backspace стирает слово, Alt+Backspace и Alt+Enter — с Esc впереди.
        let bytes: Option<&[u8]> = match code {
            keys::BACKSPACE if ctrl => Some(b"\x08"),
            keys::BACKSPACE => Some(b"\x1b\x7f"),
            keys::ENTER | keys::NUMPAD_ENTER if alt => Some(b"\x1b\r"),
            keys::ENTER | keys::NUMPAD_ENTER => Some(b"\r"),
            _ => None,
        };
        if let Some(bytes) = bytes {
            if let Some(s) = self.sessions.active_mut() {
                s.send_bytes(bytes);
            }
            self.repaint();
            return true;
        }
        if let (Some(ch), Some(id), true) = (ch, self.active_window(), ctrl && shift) {
            // В байтах терминала Ctrl+Shift+T и Ctrl+T одинаковы, а окну важна разница.
            let mods = wayland::Mods { shift, ctrl, alt };
            let key = wayland::Key::Char(ch.to_ascii_lowercase());
            wayland::send(wayland::Command::Keys(id, vec![wayland::Stroke { key, mods }]));
            return true;
        }
        if ctrl && shift {
            match ch {
                Some('c') | Some('C') => {
                    self.copy_selection();
                    return true;
                }
                Some('v') | Some('V') => {
                    self.paste_clipboard();
                    return true;
                }
                _ => {}
            }
        }
        let out = if let Some(n) = name {
            encode_named_key(n, &mut mods, app)
        } else if let Some(c) = ch {
            encode_text_input(&c.to_string(), &mut mods, app)
        } else {
            return false;
        };
        mods.consume_oneshots();
        self.mods = mods;
        self.run_output(out);
        true
    }
}

/// Создаёт сеанс и запускает для него PTY.
fn start_session(core: &Shared, rows: u16, cols: u16) -> bool {
    spawn_session_inner(core, rows, cols, true, pty::SessionKind::Default).is_some()
}

fn spawn_session_inner(
    core: &Shared,
    rows: u16,
    cols: u16,
    activate: bool,
    kind: pty::SessionKind,
) -> Option<u64> {
    let _p = prof::scope("pty.spawn");
    let (id, home) = {
        let mut c = lock(core);
        let scroll = c.config.scrollback_rows;
        let id = if activate {
            c.sessions.add_session(rows, cols, scroll)?
        } else {
            c.sessions.add_session_inactive(rows, cols, scroll)?
        };
        if activate {
            if let Some(panes) = c.panes.as_mut() {
                let focused = panes.focused_id();
                panes.assign(focused, id);
            } else {
                c.panes = Some(PaneManager::new(id));
            }
        }
        let snowing = c.ui.snow;
        if let Some(s) = c.sessions.by_id_mut(id) {
            s.snow = snow::first(snowing);
        }
        (id, c.home.clone())
    };
    let mut env = crate::android::termux_env();
    env.extend(wayland::env());
    let out_core = core.clone();
    let exit_core = core.clone();
    let callbacks = pty::PtyCallbacks {
        on_output: Box::new(move |bytes: &[u8]| {
            let _p = prof::scope("pty.feed");
            let (bell, clip, mode) = {
                let mut c = lock(&out_core);
                let mode = c.config.bell;
                let r = c.sessions.by_id_mut(id).map(|s| s.feed(bytes));
                c.repaint();
                match r {
                    Some((b, cl)) => (b, cl, mode),
                    None => (false, None, mode),
                }
            };
            if bell && mode == BellMode::Vibrate {
                jni_bridge::haptic(2);
            }
            if let Some(text) = clip {
                crate::android::set_clipboard(&text);
            }
        }),
        on_exit: Box::new(move |code| {
            let mut c = lock(&exit_core);
            c.player.closed(id);
            let Some(s) = c.sessions.by_id_mut(id) else { return };
            s.mark_exited(code);
            if s.finished_cleanly() && !c.quit {
                drop(c);
                api::close(&exit_core, id);
            } else {
                c.repaint();
            }
        }),
    };
    match pty::spawn_session(rows, cols, id, &home, &env, kind, callbacks) {
        Ok(spawned) => {
            let mut c = lock(core);
            if let Some(s) = c.sessions.by_id_mut(id) {
                s.attach_pty(spawned);
            }
            c.notify_service();
            c.repaint();
        }
        Err(e) => {
            log::error!("PTY: {e}");
            let mut c = lock(core);
            if let Some(s) = c.sessions.by_id_mut(id) {
                let _ = s.feed(format!("PTY: {e}\r\n").as_bytes());
            }
            c.repaint();
        }
    }
    Some(id)
}

/// Корневой вид: состояние интерфейса, который не нужен потокам PTY.
struct Root {
    core: Shared,
    setup: Option<bootstrap::Setup>,
    /// Окно, у которого фокус клавиатуры.
    window_focus: Option<wayland::WindowId>,
    /// Окно, которое занимает весь экран.
    window_full: Option<wayland::WindowId>,
    /// Сеанс последнего окна: к нему возвращает язычок в терминале.
    last_window: Option<u64>,
    /// Что открыто над кнопками окна.
    window_panel: wayland::Panel,
    /// Кнопки окна спрятаны в полоску. Как и `toolbar_visible`, не сохраняется: после запуска всё на месте.
    bar_hidden: bool,
    pane_caches: HashMap<u32, Arc<Mutex<RendererCache>>>,
    pane_targets: HashMap<u32, Arc<Mutex<Option<SessionSnapshotTarget>>>>,
    split_bounds: Arc<Mutex<SplitRect>>,
    pane_drag: Option<PaneDragState>,
    selection_scroll: Option<(renderer::SelectionScroll, gpui::Task<()>)>,
    divider_preview: Option<(Vec<bool>, f32)>,
    show_pane_titles: bool,
    drawer_open: bool,
    drawer_drag: Option<f32>,
    /// Место в списке настроек: возврат с вложенной страницы его сохраняет.
    page_scroll: gpui::ScrollHandle,
    /// Настройки листаются к поиску: начало и место, откуда.
    to_top: Option<(Instant, gpui::Pixels)>,
    /// Когда обновлялись подписи списка сеансов.
    described: Option<Instant>,
    /// Клавиши терминала. У окон своя панель.
    toolbar_visible: bool,
    nav_visible: bool,
    page: ToolbarPage,
    /// Страница окна, пока открыт терминал, и наоборот.
    other_page: ToolbarPage,
    /// Пользователь коснулся терминала: страница ввода открыта, но печать идёт в оболочку.
    draft_blurred: bool,
    modal: ModalState,
    dark: bool,
    font_size: f32,
    font_gen: u64,
    custom_font: Option<Arc<Vec<u8>>>,
    keep_screen_on: bool,
    status_bar: bool,
    nav_bar: bool,
    glass_keys: bool,
    own_keyboard: bool,
    /// Куда своя клавиатура печатала в прошлом кадре.
    was_own: Option<Typing>,
    /// Своя клавиатура была открыта, когда ушли из терминала: по возвращении она откроется снова.
    keyboard_back: bool,
    keyboard_shown: bool,
    /// Занимала ли клавиатура Android место на экране в прошлом кадре.
    android_keys: bool,
    blink_on: bool,
    radial: Option<RadialState>,
    macro_view: macro_ui::View,
    viewport: (f32, f32),
    scale: f32,
    hud: bool,
    prof_paused: bool,
    prof_open: bool,
    prof_float: Rc<prof::Float>,
    prof_sync: bool,
    /// Автотест кадров (файл ~/.termux/gpui-gfx.conf, строка bench=1): до этого момента рисуем кадры непрерывно.
    bench_until: Option<Instant>,
    bench_scene: String,
    prof_rows: Vec<prof::Row>,
    /// Момент последнего ввода, ещё не отражённого в кадре (для замера «ввод→кадр»).
    input_at: Option<Instant>,
    last_render: Option<Instant>,
    last_gap_ms: f32,
    /// Запись состояния уже запланирована.
    saving: bool,
}

impl Root {
    fn new(core: Shared) -> Self {
        let (ui, custom_font, split_bounds) = {
            let c = lock(&core);
            (
                c.ui.clone(),
                c.config.custom_font.clone().map(Arc::new),
                c.split_bounds.clone(),
            )
        };
        Self {
            core,
            setup: None,
            window_focus: None,
            window_full: None,
            last_window: None,
            window_panel: Default::default(),
            bar_hidden: false,
            pane_caches: HashMap::new(),
            pane_targets: HashMap::new(),
            split_bounds,
            pane_drag: None,
            selection_scroll: None,
            divider_preview: None,
            show_pane_titles: ui.pane_titles,
            drawer_open: false,
            drawer_drag: None,
            page_scroll: Default::default(),
            to_top: None,
            described: None,
            toolbar_visible: true,
            nav_visible: ui.toolbar_nav,
            page: ToolbarPage::ExtraKeys,
            other_page: ToolbarPage::ExtraKeys,
            draft_blurred: false,
            modal: ModalState::None,
            dark: ui.dark,
            font_size: ui.font_size,
            font_gen: 1,
            custom_font,
            keep_screen_on: ui.keep_screen_on,
            status_bar: ui.status_bar,
            nav_bar: ui.nav_bar,
            glass_keys: ui.glass_keys,
            own_keyboard: ui.own_keyboard,
            was_own: None,
            keyboard_back: false,
            keyboard_shown: false,
            android_keys: false,
            blink_on: true,
            radial: None,
            macro_view: Default::default(),
            viewport: (1080.0, 2400.0),
            scale: 1.0,
            hud: false,
            prof_paused: false,
            prof_open: false,
            prof_float: Default::default(),
            prof_sync: false,
            bench_until: None,
            bench_scene: String::new(),
            prof_rows: Vec::new(),
            input_at: None,
            last_render: None,
            last_gap_ms: 1000.0,
            saving: false,
        }
    }

    /// Запоминает вид. Запись чуть позже: щипок меняет шрифт десятки раз в секунду.
    fn remember(&mut self, cx: &mut Context<Self>) {
        let mut c = lock(&self.core);
        c.ui = state::Ui {
            dark: self.dark,
            font_size: self.font_size,
            toolbar_nav: self.nav_visible,
            pane_titles: self.show_pane_titles,
            keep_screen_on: self.keep_screen_on,
            status_bar: self.status_bar,
            nav_bar: self.nav_bar,
            glass_keys: self.glass_keys,
            own_keyboard: self.own_keyboard,
            ..std::mem::take(&mut c.ui)
        };
        drop(c);
        if std::mem::replace(&mut self.saving, true) {
            return;
        }
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(700)).await;
            let _ = weak.update(cx, |root: &mut Root, _| {
                root.saving = false;
                lock(&root.core).save_state();
            });
        })
        .detach();
    }

    /// Панели Android: окно программы на весь экран прячет обе, иначе решают настройки.
    fn sync_bars(&self) {
        let full = self.window_full.is_some();
        jni_bridge::set_bars(self.status_bar && !full, self.nav_bar && !full);
    }

    /// Сеансы запущены: применяет сохранённое и один раз просит не ограничивать работу в фоне.
    fn started(&mut self) {
        if self.keep_screen_on {
            jni_bridge::set_keep_screen_on(true);
        }
        if !(self.status_bar && self.nav_bar) {
            self.sync_bars();
        }
        let mut c = lock(&self.core);
        if paths::paths().standalone() && !std::mem::replace(&mut c.ui.asked_background, true) {
            c.save_state();
            drop(c);
            if !crate::android::is_unrestricted() {
                crate::android::request_unrestricted();
            }
        }
    }

    /// Вставляет присланное из «Поделиться», как только оболочка ждёт команду. Enter не нажимает.
    fn take_shared(&mut self) {
        {
            let mut c = lock(&self.core);
            if !c.shared || !c.sessions.active().is_some_and(|s| s.at_prompt()) {
                return;
            }
            c.shared = false;
        }
        let text = state::clean_shared(&jni_bridge::take_shared());
        if text.contains('\n') {
            self.modal = ModalState::ConfirmPaste { text };
        } else if let Some(s) = lock(&self.core).sessions.active_mut() {
            s.paste_text(&text);
        }
    }

    fn set_keyboard(&mut self, show: bool) {
        self.keyboard_shown = show;
        let own = show && self.own_typing().is_some();
        softkeys::show(own);
        if show && !own {
            gpui_mobile::show_keyboard();
        } else {
            gpui_mobile::hide_keyboard();
        }
    }

    /// Клавиатуру Android закрывают и без нас: жестом «Назад» или её же кнопкой. Иначе следующее нажатие
    /// «прятало» бы уже спрятанную.
    fn android_keyboard(&mut self, open: bool) {
        if std::mem::replace(&mut self.android_keys, open) != open && !softkeys::shown() {
            self.keyboard_shown = open;
        }
    }

    /// Касание поля: оно открывает клавиатуру, а если она уже открыта, может открыть меню.
    fn field_tapped(&mut self) {
        if !self.keyboard_shown {
            lock(&self.core).close_menus();
        }
        self.set_keyboard(true);
    }

    /// Телефон боком: строк и так мало, всё лишнее убирается.
    fn low(&self) -> bool {
        self.viewport.0 > self.viewport.1 && self.viewport.1 < 480.0
    }

    /// Куда сейчас печатает своя клавиатура: в терминал и окна программ или в поле приложения.
    fn own_typing(&self) -> Option<Typing> {
        let c = lock(&self.core);
        match c.route {
            _ if !self.own_keyboard => None,
            Route::Terminal => Some(Typing::Terminal),
            _ => c.in_form().then_some(Typing::Form),
        }
    }

    /// Enter в поле: имя сохраняется, у страницы прячется клавиатура.
    fn finish_form(&mut self, cx: &mut Context<Self>) {
        let route = {
            let mut c = lock(&self.core);
            if !std::mem::take(&mut c.form_done) {
                return;
            }
            c.route
        };
        match route {
            Route::Field => self.set_keyboard(false),
            Route::Rename => self.handle(UiCommand::ConfirmRenameSession, cx),
            Route::Macro => self.handle(UiCommand::EditMacros(macro_editor::Action::Done), cx),
            Route::Terminal | Route::TextInput => {}
        }
    }

    /// Своя клавиатура для поля приложения и её высота. Лежит поверх всего у нижнего края, а страницы и окна
    /// заканчиваются над ней.
    fn form_keyboard(&self, eff: gpui::Edges<gpui::Pixels>, width: gpui::Pixels, height: gpui::Pixels) -> Option<(gpui::AnyElement, gpui::Pixels)> {
        if !softkeys::shown() || !lock(&self.core).in_form() {
            return None;
        }
        let low = self.low();
        let (left, right) = (eff.left.max(px(3.0)), eff.right.max(px(3.0)));
        let high = px(softkeys::height(low));
        let at = gpui::point(left, height - eff.bottom - high);
        softkeys::place(Some((gpui::Bounds::new(at, gpui::size(width - left - right, high)), self.core.clone())), low, true);
        let skin = softkeys::Skin::new(self.dark, None);
        let keys = div().absolute().left_0().right_0().bottom_0().pb(eff.bottom).pl(left).pr(right).bg(skin.back).occlude();
        Some((keys.child(softkeys::render(&self.core, &skin, low, None)).into_any_element(), high))
    }

    /// Открыли страницу или поле: клавиатура меняется на подходящую.
    fn sync_keyboard(&mut self, cx: &mut Context<Self>) {
        self.finish_form(cx);
        match softkeys::take_asked() {
            Some(softkeys::Ask::Hide) => {
                if self.own_typing() == Some(Typing::Terminal) {
                    softkeys::open(&self.core, None);
                }
                self.set_keyboard(false);
            }
            Some(softkeys::Ask::Dock) => self.handle(UiCommand::Tool(softpanel::Tool::Dock), cx),
            // У окон прозрачность своя, отдельно от терминала.
            Some(softkeys::Ask::Glass) if lock(&self.core).active_window().is_some() => self.window_command(wayland::WindowCommand::Glass, cx),
            Some(softkeys::Ask::Glass) => self.handle(UiCommand::ToggleGlassKeys, cx),
            Some(softkeys::Ask::Menu) => self.handle(UiCommand::OpenContextMenu, cx),
            Some(softkeys::Ask::System) => {
                self.handle(UiCommand::ToggleOwnKeyboard, cx);
                jni_bridge::toast(tr("Своя клавиатура включается в настройках", "Turn the own keyboard back on in the settings"));
                self.was_own = None;
                self.bind_editor(true);
                self.set_keyboard(true);
            }
            None => {}
        }
        let own = self.own_typing();
        let was = std::mem::replace(&mut self.was_own, own);
        if own == was {
            return;
        }
        let android = jni_bridge::insets_px().2 > 0;
        match own {
            Some(Typing::Terminal) => {
                let back = std::mem::take(&mut self.keyboard_back);
                if back || android || softkeys::shown() {
                    // Ради поля её открывали, а в терминале она была спрятана.
                    self.set_keyboard(back || android || was != Some(Typing::Form));
                }
            }
            Some(Typing::Form) if android => {
                self.bind_editor(true);
                self.set_keyboard(true);
            }
            Some(Typing::Form) => {}
            None if softkeys::shown() => {
                softkeys::show(false);
                let (route, form) = {
                    let c = lock(&self.core);
                    (c.route, c.in_form())
                };
                // Свою выключили или открылся черновик: печатать продолжают на клавиатуре Android.
                if form || matches!(route, Route::Terminal | Route::TextInput) {
                    self.bind_editor(true);
                    self.set_keyboard(true);
                }
            }
            None => {}
        }
    }

    fn toolbar_shown(&self) -> bool {
        if self.window_focus.is_some() {
            !self.bar_hidden && self.window_panel == wayland::Panel::Keys
        } else {
            self.toolbar_visible
        }
    }

    fn sync_route(&mut self) {
        // У своей клавиатуры для текста есть вкладка, старая страница нужна только клавиатуре Android.
        if self.page == ToolbarPage::TextInput && self.own_keyboard {
            self.page = ToolbarPage::ExtraKeys;
        }
        let draft_page = self.toolbar_shown() && self.page == ToolbarPage::TextInput;
        self.draft_blurred &= draft_page;
        let toolbar = self.toolbar_shown();
        let mut c = lock(&self.core);
        let macros = if softkeys::shown() { c.dock() == Some(softkeys::Tab::Macros) } else { toolbar && self.page == ToolbarPage::Macros };
        if !macros || c.pages.kind.is_some() || self.drawer_open || !matches!(self.modal, ModalState::None) {
            c.player.stop_repeats();
        }
        let was = c.route;
        c.route = if c.editor.is_some() {
            Route::Macro
        } else if c.pages.kind.is_some() {
            Route::Field
        } else if matches!(self.modal, ModalState::RenameSession { .. }) {
            Route::Rename
        } else if draft_page && !self.draft_blurred {
            Route::TextInput
        } else {
            Route::Terminal
        };
        if was == Route::Terminal && c.route != was {
            self.keyboard_back = softkeys::shown();
        }
        let draft = c.route == Route::TextInput;
        if draft != (was == Route::TextInput) {
            let text = draft.then(|| c.text_buf.clone());
            (c.text_sel, c.text_menu) = ((c.text_buf.len(), c.text_buf.len()), false);
            drop(c);
            jni_bridge::set_draft(text.as_deref());
            // Rebind an already visible keyboard without closing it between tabs.
            if jni_bridge::insets_px().2 > 0 {
                self.set_keyboard(true);
            }
        }
    }

    fn grid_size(&self) -> (u16, u16) {
        let c = lock(&self.core);
        c.sessions
            .active()
            .map(|s| s.parser.screen().size())
            .unwrap_or((24, 80))
    }

    fn step_selection_scroll(&mut self) -> bool {
        let Some((edge, _)) = &self.selection_scroll else {
            return false;
        };
        if self.drawer_open || !matches!(self.modal, ModalState::None) {
            return false;
        }
        let mut c = lock(&self.core);
        if c.pages.kind.is_some()
            || c.panes
                .as_ref()
                .is_some_and(|p| p.focused_id() != edge.pane_id)
        {
            return false;
        }
        c.sessions
            .active_mut()
            .is_some_and(|s| s.id == edge.session_id && s.scroll_selection(edge.step, edge.idx))
    }

    fn set_selection_scroll(
        &mut self,
        edge: Option<renderer::SelectionScroll>,
        cx: &mut Context<Self>,
    ) {
        let Some(edge) = edge else {
            self.selection_scroll = None;
            return;
        };
        if let Some((current, _)) = &mut self.selection_scroll {
            *current = edge;
            return;
        }
        // Only run a timer while the finger is at an edge. Dropping the task
        // cancels a pending tick on release, cancellation or movement back inside.
        let task = cx.spawn(async move |weak, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(65))
                .await;
            let keep = weak.update(cx, |root: &mut Root, cx| {
                if !root.step_selection_scroll() {
                    root.selection_scroll = None;
                    return false;
                }
                cx.notify();
                true
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
        });
        self.selection_scroll = Some((edge, task));
    }

    fn canvas_action(&mut self, action: CanvasAction, cx: &mut Context<Self>) {
    let _p = prof::scope("ui.canvas_act");
        self.input_at.get_or_insert_with(Instant::now);
        if !matches!(action, CanvasAction::Repaint) {
            // К терминалу прикоснулись: он снова шириной с экран телефона, а не с окно браузера.
            if let Some(s) = lock(&self.core).sessions.active_mut() {
                s.held = None;
            }
        }
        match action {
            CanvasAction::OpenUrlPrompt(url) => self.modal = ModalState::SelectUrlAction { url },
            CanvasAction::ShowIme => {
                // Сначала сменить получателя ввода, затем показать клавиатуру уже для него.
                self.draft_blurred = self.toolbar_shown() && self.page == ToolbarPage::TextInput;
                self.sync_route();
                self.set_keyboard(true);
            }
            CanvasAction::HapticLongPress => jni_bridge::haptic(1),
            CanvasAction::CopyOrPaste | CanvasAction::Paste => {
                let selected = lock(&self.core).sessions.active().is_some_and(|s| s.selection.is_some());
                let copy = selected && matches!(action, CanvasAction::CopyOrPaste);
                return self.handle(if copy { UiCommand::CopySelection } else { UiCommand::PasteRequest }, cx);
            }
            CanvasAction::DrawerDrag(off) => self.drawer_drag = off,
            CanvasAction::SetDrawerOpen(open) => {
                self.drawer_open = open;
                self.drawer_drag = None;
            }
            CanvasAction::StepFontSize(d) => self.change_font(d),
            CanvasAction::SelectionScroll(edge) => self.set_selection_scroll(edge, cx),
            CanvasAction::Repaint => {}
            CanvasAction::RadialStart(x, y) => {
                let mut c = lock(&self.core);
                if let Some(s) = c.sessions.active_mut() {
                    s.selection = None;
                }
                let labels: Vec<String> = c
                    .config
                    .macros
                    .items
                    .iter()
                    .take(radial::MAX_ITEMS)
                    .map(|m| m.name.clone())
                    .collect();
                drop(c);
                self.radial = RadialState::new(x, y, &labels, self.viewport);
                if self.radial.is_some() {
                    jni_bridge::haptic(1);
                }
            }
            CanvasAction::RadialMove(x, y) => {
                if let Some(r) = self.radial.as_mut() {
                    if r.move_to(x, y) {
                        jni_bridge::haptic(0);
                    }
                }
            }
            CanvasAction::RadialEnd(x, y) => {
                if let Some(mut r) = self.radial.take() {
                    r.move_to(x, y);
                    if let Some(i) = r.sel {
                        macro_player::start(&self.core, i, Trigger::Once);
                    }
                }
            }
            CanvasAction::RadialCancel => self.radial = None,
            CanvasAction::FocusPane(pane_id) => {
                // The first tap on an inactive pane consumes the click before ShowIme.
                // Rebind an open keyboard via sync_route without opening one on a swipe.
                lock(&self.core).focus_pane(pane_id);
                self.draft_blurred = self.toolbar_shown() && self.page == ToolbarPage::TextInput;
            }
        }
        self.sync_route();
        self.remember(cx);
        cx.notify();
    }

    fn split_action(&mut self, action: SplitAction, cx: &mut Context<Self>) {
        let _p = prof::scope("ui.split_act");
        self.input_at.get_or_insert_with(Instant::now);
        match action {
            SplitAction::OpenSessions(pane_id) => {
                lock(&self.core).focus_pane(pane_id);
                self.drawer_open = true;
            }
            SplitAction::ResizeDivider { path, ratio, commit } => {
                if commit {
                    self.divider_preview = None;
                    if let Some(panes) = lock(&self.core).panes.as_mut() {
                        panes.set_divider_ratio(&path, ratio);
                    }
                } else {
                    self.divider_preview = Some((path, ratio));
                }
            }
            SplitAction::CancelResize => self.divider_preview = None,
            SplitAction::DragMove {
                pane_id,
                local_x,
                local_y,
            } => {
                let bounds = self
                    .split_bounds
                    .lock()
                    .map(|b| SplitRect::new(0.0, 0.0, b.w, b.h))
                    .unwrap_or_else(|_| SplitRect::new(0.0, 0.0, 360.0, 640.0));
                let c = lock(&self.core);
                if let Some(panes) = c.panes.as_ref() {
                    let (rects, _) = panes.layout(bounds);
                    let mut drop_target = None;
                    let mut drop_zone = None;
                    for r in &rects {
                        if r.pane_id == pane_id || r.rect.w <= 0.0 || r.rect.h <= 0.0 {
                            continue;
                        }
                        if r.rect.contains(local_x, local_y) {
                            let fx = (local_x - r.rect.x) / r.rect.w;
                            let fy = (local_y - r.rect.y) / r.rect.h;
                            drop_target = Some(r.pane_id);
                            drop_zone = Some(SplitNode::zone_for(fx, fy));
                            break;
                        }
                    }
                    let src_color = panes.color_of(pane_id);
                    let src_title = panes
                        .session_of(pane_id)
                        .and_then(|sid| c.sessions.by_id(sid))
                        .map(|s| s.display_name().to_string())
                        .unwrap_or_else(|| "bash".to_string());
                    self.pane_drag = Some(PaneDragState {
                        src_pane_id: pane_id,
                        src_color,
                        src_title,
                        drag_x: local_x,
                        drag_y: local_y,
                        drop_target,
                        drop_zone,
                    });
                }
            }
            SplitAction::DragEnd { commit } => {
                if let Some(drag) = self.pane_drag.take() {
                    if commit {
                        if let (Some(target), Some(zone)) = (drag.drop_target, drag.drop_zone) {
                            let mut c = lock(&self.core);
                            let focused_sid = c
                                .panes
                                .as_mut()
                                .and_then(|p| p.dock(drag.src_pane_id, target, zone));
                            if let Some(sid) = focused_sid {
                                c.sessions.switch_to_id(sid);
                            }
                        }
                    }
                }
            }
        }
        self.sync_route();
        self.remember(cx);
        cx.notify();
    }

    // Keep the target pane stable even when its header was tapped while another
    // pane had focus. Opening the chooser alone must not redirect keyboard input.
    fn request_split(&mut self, pane_id: u32, orientation: SplitOrientation) {
        let choose = {
            let c = lock(&self.core);
            let Some(panes) = c.split_target(pane_id) else { return };
            c.sessions.len() > panes.count()
        };
        if choose {
            self.modal = ModalState::ChooseSplit { pane_id, orientation };
        } else {
            self.place_session(pane_id, orientation, None);
        }
    }

    fn place_session(&mut self, pane_id: u32, orientation: SplitOrientation, existing: Option<u64>) {
        self.modal = ModalState::None;
        {
            let c = lock(&self.core);
            let Some(panes) = c.split_target(pane_id) else { return };
            if let Some(sid) = existing {
                if c.sessions.by_id(sid).is_none() || panes.pane_for_session(sid).is_some() {
                    return;
                }
            }
        }
        let sid = match existing {
            Some(sid) => sid,
            None => {
                let (rows, cols) = self.grid_size();
                let Some(sid) = spawn_session_inner(&self.core, rows, cols, false, pty::SessionKind::Default) else { return };
                sid
            }
        };
        let mut c = lock(&self.core);
        if let Some(new_pane) = c.panes.as_mut().and_then(|p| p.split(pane_id, orientation, sid)) {
            c.focus_pane(new_pane);
            self.drawer_open = false;
            self.drawer_drag = None;
        } else if existing.is_none() {
            if let Some(idx) = c.sessions.session_ids().iter().position(|&id| id == sid) {
                c.sessions.close_at(idx);
                c.notify_service();
            }
        }
    }

    fn ensure_pane_handles(
        &mut self,
        pane_id: u32,
    ) -> (
        Arc<Mutex<RendererCache>>,
        Arc<Mutex<Option<SessionSnapshotTarget>>>,
    ) {
        let cache = self
            .pane_caches
            .entry(pane_id)
            .or_insert_with(|| Arc::new(Mutex::new(RendererCache::default())))
            .clone();
        let target = self
            .pane_targets
            .entry(pane_id)
            .or_insert_with(|| {
                let c2 = self.core.clone();
                let t = SessionSnapshotTarget::new(move |f| {
                    let mut g = lock(&c2);
                    let sid = match g.panes.as_ref() {
                        Some(panes) => panes.session_of(pane_id),
                        None => g.sessions.active().map(|s| s.id),
                    };
                    if let Some(s) = sid.and_then(|id| g.sessions.by_id_mut(id)) {
                        f(s);
                    }
                });
                Arc::new(Mutex::new(Some(t)))
            })
            .clone();
        (cache, target)
    }

    fn change_font(&mut self, delta: f32) {
        self.font_size = (self.font_size + delta).clamp(6.0, 48.0);
    }

    fn press_extra_key(&mut self, row: usize, col: usize, use_popup: bool) {
        let mut c = lock(&self.core);
        let Some(mut spec) = c.config.extra_keys.get(row).and_then(|r| r.get(col)).cloned() else {
            return;
        };
        if use_popup {
            if let Some(p) = spec.popup.clone() {
                spec = *p;
            }
        }
        if let Some(seq) = spec.macro_seq.clone() {
            let app = c.app_cursor();
            for out in encode_key_combo(&seq, app) {
                c.run_output(out);
            }
            return;
        }
        let name = spec.key.to_uppercase();
        let now = now_ms();
        match name.as_str() {
            "CTRL" => {
                let mut l = c.last_tap[0];
                c.mods.ctrl.on_tap(now, &mut l);
                c.last_tap[0] = l;
            }
            "ALT" => {
                let mut l = c.last_tap[1];
                c.mods.alt.on_tap(now, &mut l);
                c.last_tap[1] = l;
            }
            "SHIFT" => {
                let mut l = c.last_tap[2];
                c.mods.shift.on_tap(now, &mut l);
                c.last_tap[2] = l;
            }
            "FN" => {
                let mut l = c.last_tap[3];
                c.mods.fn_mod.on_tap(now, &mut l);
                c.last_tap[3] = l;
            }
            _ => {
                let app = c.app_cursor();
                let mut mods = c.mods;
                let out = encode_named_key(&spec.key, &mut mods, app);
                c.mods = mods;
                drop(c);
                self.run_ui_output(out);
                return;
            }
        }
        c.repaint();
    }

    fn run_ui_output(&mut self, out: KeyOutput) {
        match out {
            KeyOutput::ToggleKeyboard => {
                let show = !self.keyboard_shown;
                self.set_keyboard(show);
            }
            KeyOutput::ToggleDrawer => self.drawer_open = !self.drawer_open,
            KeyOutput::ToggleToolbar => self.toolbar_visible = !self.toolbar_visible,
            other => lock(&self.core).run_output(other),
        }
    }

    /// Системная «Назад» закрывает то, что лежит сверху. `false` — закрывать нечего.
    fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let (full, editor, page, selection, window, terminal) = {
            let mut c = lock(&self.core);
            let selection = c.sessions.active().is_some_and(|s| s.selection.is_some());
            let window = c.active_window().is_some();
            let terminal = window && c.last_terminal().is_some();
            (std::mem::take(&mut c.fullscreen), c.editor.is_some(), c.pages.kind, selection, window, terminal)
        };
        if self.setup.is_some() {
            return false;
        }
        // Клавиатура поля прячется первой, как клавиатура Android.
        let form = softkeys::shown() && self.own_typing() == Some(Typing::Form);
        let above = editor || page.is_some() || self.radial.is_some() || self.drawer_open || !matches!(self.modal, ModalState::None);
        if full {
        } else if softkeys::shown() && !above && {
            let c = lock(&self.core);
            c.no_letters() || matches!(c.dock(), Some(softkeys::Tab::Text | softkeys::Tab::Translate))
        } {
            softkeys::open(&self.core, None);
        } else if form || (softkeys::shown() && !above) {
            self.set_keyboard(false);
        } else if editor {
            self.handle(UiCommand::EditMacros(macro_editor::Action::Back), cx);
        } else if self.radial.take().is_some() {
        } else if !matches!(self.modal, ModalState::None) {
            self.handle(UiCommand::CancelModal, cx);
        } else if page == Some(pages::PageKind::Rakit) {
            // Страница пользователя сначала закрывает своё.
            rakit_page::hardware_key(4, 0, false, false);
        } else if page.is_some() {
            self.handle_page(PageCmd::Close, cx);
        } else if self.drawer_open {
            self.handle(UiCommand::CloseDrawer, cx);
        } else if widget_view::close() {
        } else if std::mem::take(&mut lock(&self.core).text_menu) {
        } else if selection {
            self.handle(UiCommand::ClearSelection, cx);
        } else if window && self.window_panel != wayland::Panel::None {
            self.window_panel = wayland::Panel::None;
        } else if terminal {
            // Из окна программы — в терминал. Программа остаётся открытой.
            self.handle(UiCommand::Window(wayland::WindowCommand::Terminal), cx);
        } else {
            return false;
        }
        cx.notify();
        true
    }

    fn draft_command(&mut self, command: DraftCommand) {
        use draft_field::{to_units, COPY, SELECT_ALL};
        self.draft_blurred = false;
        self.sync_route();
        let mut c = lock(&self.core);
        let mut menu = None;
        let (start, end) = match command {
            DraftCommand::Tap(at) | DraftCommand::Caret(at) => (at, at),
            DraftCommand::Select(start, end) => (start, end),
            DraftCommand::Menu(item) => {
                menu = Some(item);
                // После «Копировать» выделение снимается, остальное решит поле Android.
                if item == COPY { (c.text_sel.1, c.text_sel.1) } else { c.text_sel }
            }
        };
        let fit = |at: usize| c.text_buf.floor_char_boundary(at);
        let sel = (fit(start), fit(end));
        let units = (to_units(&c.text_buf, sel.0), to_units(&c.text_buf, sel.1));
        c.text_sel = sel;
        c.text_menu = matches!(command, DraftCommand::Select(..)) || menu == Some(SELECT_ALL);
        drop(c);
        if let Some(item) = menu {
            jni_bridge::draft_menu(item);
        }
        if menu.is_none_or(|item| item == COPY) {
            // Android ждёт начало раньше конца.
            jni_bridge::select_draft(units.0.min(units.1), units.0.max(units.1));
        }
        if matches!(command, DraftCommand::Tap(_)) {
            self.set_keyboard(true);
        }
    }

    fn handle(&mut self, cmd: UiCommand, cx: &mut Context<Self>) {
    let _p = prof::scope("ui.handle");
        self.input_at.get_or_insert_with(Instant::now);
        match cmd {
            UiCommand::SelectSession(sid) => {
                let mut c = lock(&self.core);
                if c.sessions.by_id(sid).is_some() {
                    if let Some(panes) = c.panes.as_mut() {
                        panes.select_session(sid);
                    }
                    c.sessions.switch_to_id(sid);
                }
                self.drawer_open = false;
            }
            UiCommand::PlaceSession { pane_id, orientation, session } => {
                self.place_session(pane_id, orientation, session);
            }
            UiCommand::ShowOnly(sid) => {
                let mut c = lock(&self.core);
                if let Some(pane) = c.panes.as_mut().and_then(|p| p.keep_only(sid)) {
                    c.focus_pane(pane);
                    self.drawer_open = false;
                }
                self.modal = ModalState::None;
            }
            UiCommand::SwapWithActive(sid) => {
                let mut c = lock(&self.core);
                if let Some(panes) = c.panes.as_mut() {
                    if panes.pane_for_session(sid).is_some() && panes.assign(panes.focused_id(), sid) {
                        c.sessions.switch_to_id(sid);
                        self.drawer_open = false;
                    }
                }
                self.modal = ModalState::None;
            }
            UiCommand::NewSession => {
                let (rows, cols) = self.grid_size();
                if start_session(&self.core, rows, cols) {
                    self.drawer_open = false;
                }
            }
            UiCommand::OpenNewSession => {
                self.drawer_open = false;
                self.modal = ModalState::NewSession;
            }
            UiCommand::StartSession { kind, named } => {
                self.modal = ModalState::None;
                let (rows, cols) = self.grid_size();
                if spawn_session_inner(&self.core, rows, cols, true, kind).is_some() && named {
                    let id = lock(&self.core).sessions.active().map(|s| s.id);
                    if let Some(id) = id {
                        self.handle(UiCommand::StartRenameSession(id), cx);
                    }
                }
            }
            UiCommand::CloseSession(id) => {
                lock(&self.core).close_session(id);
                self.modal = ModalState::None;
            }
            UiCommand::AskClose(id) => {
                let mut c = lock(&self.core);
                let busy = c.sessions.by_id_mut(id).filter(|s| s.command_running()).map(|s| s.describe()).is_some();
                self.modal = if busy { ModalState::ConfirmClose(id) } else { ModalState::None };
                if !busy {
                    c.close_session(id);
                }
            }
            UiCommand::AskClosePane(pane) => {
                let id = lock(&self.core).panes.as_ref().and_then(|p| p.session_of(pane));
                if let Some(id) = id {
                    self.handle(UiCommand::AskClose(id), cx);
                }
            }
            UiCommand::OpenSessionMenu(id) => self.modal = ModalState::SessionMenu(id),
            UiCommand::StartRenameSession(id) => {
                let mut c = lock(&self.core);
                let name = form::Line::new(c.sessions.by_id(id).map(|s| s.display_name().to_string()).unwrap_or_default());
                c.rename = name.clone();
                c.rename_id = id;
                self.modal = ModalState::RenameSession { session_id: id, buffer: name };
                drop(c);
                self.sync_route();
                self.set_keyboard(true);
            }
            UiCommand::ConfirmRenameSession => {
                lock(&self.core).apply_rename();
                self.modal = ModalState::None;
            }
            UiCommand::Rename(command) => {
                lock(&self.core).form_edit(command);
                if matches!(command, DraftCommand::Tap(_)) {
                    self.field_tapped();
                }
            }
            UiCommand::CancelModal => self.modal = ModalState::None,
            UiCommand::OpenDrawer => self.drawer_open = true,
            UiCommand::CloseDrawer => self.drawer_open = false,
            UiCommand::ToggleDrawer => self.drawer_open = !self.drawer_open,
            UiCommand::Draft(command) => self.draft_command(command),
            UiCommand::ToggleKeyboard => {
                self.drawer_open = false;
                let show = !self.keyboard_shown;
                self.set_keyboard(show);
            }
            UiCommand::Window(command) => self.window_command(command, cx),
            UiCommand::ShowToolbar => self.toolbar_visible = true,
            UiCommand::ToggleGlassKeys => self.glass_keys = !self.glass_keys,
            UiCommand::ToggleOwnKeyboard => self.own_keyboard = !self.own_keyboard,
            UiCommand::ToggleToolbarNav => self.nav_visible = !self.nav_visible,
            UiCommand::KeysPanel(panel) => softkeys::open(&self.core, panel),
            UiCommand::Tool(tool) => softpanel::act(&self.core, tool),
            UiCommand::SetToolbarPage(p) => {
                if p == ToolbarPage::TextInput && self.own_keyboard {
                    softkeys::open(&self.core, Some(softkeys::Tab::Text));
                    self.set_keyboard(true);
                } else {
                    self.page = p;
                }
            }
            UiCommand::PressExtraKey { row, col, use_popup } => self.press_extra_key(row, col, use_popup),
            UiCommand::StopMacros => lock(&self.core).player.stop(),
            UiCommand::Macro(i, trigger) => macro_player::start(&self.core, i, trigger),
            UiCommand::EditMacros(action) => self.edit_macros(action),
            UiCommand::ClearTextInput | UiCommand::BackspaceTextInput => {
                let mut c = lock(&self.core);
                if matches!(cmd, UiCommand::ClearTextInput) {
                    c.rename = Default::default();
                } else {
                    c.form_type("\u{7f}");
                }
            }
            UiCommand::CopySelection => lock(&self.core).copy_selection(),
            UiCommand::PasteRequest => {
                let text = crate::android::get_clipboard();
                if text.contains('\n') {
                    self.modal = ModalState::ConfirmPaste { text };
                } else if let Some(s) = lock(&self.core).sessions.active_mut() {
                    s.paste_text(&text);
                }
            }
            UiCommand::ConfirmPaste(text) => {
                if let Some(s) = lock(&self.core).sessions.active_mut() {
                    s.paste_text(&text);
                }
                self.modal = ModalState::None;
            }
            UiCommand::SelectAll => {
                if let Some(s) = lock(&self.core).sessions.active_mut() {
                    s.select_all();
                }
                self.modal = ModalState::None;
            }
            UiCommand::ClearSelection => {
                if let Some(s) = lock(&self.core).sessions.active_mut() {
                    s.selection = None;
                }
                self.modal = ModalState::None;
            }
            UiCommand::Update => {
                self.modal = ModalState::None;
                self.handle_page(PageCmd::OpenMod(pages::PageKind::Update), cx);
                update::download(&self.core, false);
            }
            UiCommand::SkipUpdate(build) => {
                self.modal = ModalState::None;
                let mut c = lock(&self.core);
                c.ui.skipped_build = build;
                c.save_state();
            }
            UiCommand::OpenContextMenu if lock(&self.core).active_window().is_some() => self.window_command(wayland::WindowCommand::Menu, cx),
            UiCommand::OpenContextMenu => self.modal = ModalState::ContextMenu,
            UiCommand::OpenUrlPicker => {
                let urls = lock(&self.core)
                    .sessions
                    .active_mut()
                    .map(|s| s.extract_urls())
                    .unwrap_or_default();
                self.modal = if urls.is_empty() {
                    ModalState::None
                } else {
                    ModalState::SelectUrlList { urls }
                };
            }
            UiCommand::PickUrl(url) => self.modal = ModalState::SelectUrlAction { url },
            UiCommand::UrlCopy(url) => {
                crate::android::set_clipboard(&url);
                self.modal = ModalState::None;
            }
            UiCommand::UrlOpen(url) => {
                crate::android::open_url(&url);
                self.modal = ModalState::None;
            }
            UiCommand::UrlShare(url) => {
                crate::android::share_text("", &url);
                self.modal = ModalState::None;
            }
            UiCommand::ShareTranscript => {
                let text = lock(&self.core)
                    .sessions
                    .active_mut()
                    .map(|s| s.extract_transcript())
                    .unwrap_or_default();
                crate::android::share_text("Transcript", &text);
                self.modal = ModalState::None;
            }
            UiCommand::ShareSelection => {
                let text = lock(&self.core)
                    .sessions
                    .active_mut()
                    .map(|s| s.selected_text())
                    .unwrap_or_default();
                if !text.is_empty() {
                    crate::android::share_text("", &text);
                }
                self.modal = ModalState::None;
            }
            UiCommand::ResetTerminal => {
                if let Some(s) = lock(&self.core).sessions.active_mut() {
                    s.reset_terminal();
                }
                self.modal = ModalState::None;
            }
            UiCommand::KillCurrentProcess => {
                if let Some(s) = lock(&self.core).sessions.active() {
                    s.kill_process();
                }
                self.modal = ModalState::None;
            }
            UiCommand::ChangeFontSize(d) => self.change_font(d),
            UiCommand::ToggleDarkTheme => self.dark = !self.dark,
            UiCommand::ReloadConfig => {
                let cfg = TermuxConfig::load();
                let mut c = lock(&self.core);
                self.custom_font = cfg.custom_font.clone().map(Arc::new);
                self.font_gen += 1;
                let limit = cfg.scrollback_rows;
                c.player.stop();
                c.config = cfg;
                for s in c.sessions.iter_mut() {
                    s.set_scrollback_limit(limit);
                }
            }
            UiCommand::ToggleKeepScreenOn => {
                self.keep_screen_on = !self.keep_screen_on;
                jni_bridge::set_keep_screen_on(self.keep_screen_on);
            }
            UiCommand::ToggleStatusBar => {
                self.status_bar = !self.status_bar;
                self.sync_bars();
            }
            UiCommand::ToggleNavBar => {
                self.nav_bar = !self.nav_bar;
                self.sync_bars();
            }
            UiCommand::ToggleWakeLock => {
                let mut c = lock(&self.core);
                c.wake_lock = jni_bridge::toggle_wake_lock();
                c.notify_service();
            }
            UiCommand::OpenStyle => self.modal = ModalState::StyleDialog,
            UiCommand::OpenHelp => self.modal = ModalState::HelpDialog,
            UiCommand::OpenSettings => {
                self.modal = ModalState::None;
                self.drawer_open = false;
                pages::open(&self.core, pages::PageKind::Settings);
            }
            UiCommand::ToggleHud => {
                self.hud = !self.hud;
                self.prof_paused = false;
                self.prof_open = false;
                prof::watch(self.hud);
                if !self.hud {
                    self.prof_sync = false;
                    gpui_wgpu::SYNC_GPU.store(false, std::sync::atomic::Ordering::Relaxed);
                }
                self.modal = ModalState::None;
            }
            UiCommand::ToggleGpuDriver => {
                let on = {
                    let mut c = lock(&self.core);
                    let on = c.ui.gpu_driver != Some(true);
                    c.ui.gpu_driver = Some(on);
                    on
                };
                gpu_driver::set(on, &self.core);
            }
            UiCommand::OpenPage(kind) => {
                self.modal = ModalState::None;
                self.drawer_open = false;
                pages::open(&self.core, kind);
            }
            UiCommand::OpenSplitMenu => {
                self.drawer_open = false;
                self.modal = ModalState::SplitMenu;
            }
            UiCommand::SplitPane { pane_id, orientation } => {
                self.request_split(pane_id, orientation);
            }
            UiCommand::ClosePane(pane_id) => {
                let mut c = lock(&self.core);
                if let Some(sid) = c.panes.as_mut().and_then(|p| p.close(pane_id)) {
                    c.sessions.switch_to_id(sid);
                }
                drop(c);
                self.pane_caches.remove(&pane_id);
                self.pane_targets.remove(&pane_id);
                self.drawer_open = false;
                self.modal = ModalState::None;
            }
            UiCommand::SwapFocusedPane => {
                let bounds = self
                    .split_bounds
                    .lock()
                    .map(|b| SplitRect::new(0.0, 0.0, b.w, b.h))
                    .unwrap_or_else(|_| SplitRect::new(0.0, 0.0, 360.0, 640.0));
                let mut c = lock(&self.core);
                if let Some(panes) = c.panes.as_mut() {
                    let focused = panes.focused_id();
                    let (rects, _) = panes.layout(bounds);
                    if panes.swap_with_neighbor(focused, &rects) {
                        if let Some(sid) = panes.focused_session_id() {
                            c.sessions.switch_to_id(sid);
                        }
                    }
                }
                self.modal = ModalState::None;
            }
            UiCommand::TogglePaneTitles => {
                self.show_pane_titles = !self.show_pane_titles;
            }
            UiCommand::QuitApp => {
                let mut c = lock(&self.core);
                c.save_state();
                c.quit = true;
                c.sessions.kill_all();
                drop(c);
                jni_bridge::request_shutdown();
            }
        }
        self.sync_route();
        self.remember(cx);
        cx.notify();
    }

    fn handle_page(&mut self, cmd: PageCmd, cx: &mut Context<Self>) {
    let _p = prof::scope("ui.page_cmd");
        self.input_at.get_or_insert_with(Instant::now);
        if let PageCmd::Ui(ui) = cmd {
            self.handle(ui, cx);
            return;
        }
        let cmd = if matches!(cmd, PageCmd::ToSearch) {
            self.to_top = Some((Instant::now(), self.page_scroll.offset().y));
            PageCmd::FocusField
        } else {
            cmd
        };
        let language = matches!(cmd, PageCmd::Language(_) | PageCmd::KeysLook(_));
        let typing = lock(&self.core).pages.field_focused;
        let focus = match cmd {
            PageCmd::FocusField | PageCmd::Edit(DraftCommand::Tap(_)) => true,
            PageCmd::Edit(DraftCommand::Select(..)) => !typing,
            _ => false,
        };
        match pages::handle(&self.core, cmd) {
            PageEffect::None => {}
            PageEffect::OpenDevSettings => {
                let (w, h) = self.viewport;
                wifi_adb::open_settings((w * self.scale, h * self.scale));
            }
            PageEffect::RequestStorage => jni_bridge::request_storage(),
            PageEffect::RequestBackground => crate::android::request_unrestricted(),
            PageEffect::NewSession(kind, command) => {
                pages::close(&self.core);
                let (rows, cols) = self.grid_size();
                if spawn_session_inner(&self.core, rows, cols, true, kind).is_some() {
                    if let Some(command) = command {
                        lock(&self.core).send_input(format!("{command}\r").as_bytes());
                    }
                }
            }
        }
        self.sync_route();
        if focus {
            self.field_tapped();
        } else if typing && !lock(&self.core).pages.field_focused {
            self.set_keyboard(false);
        }
        if language {
            self.remember(cx);
        }
        cx.notify();
    }

    /// Плавно ведёт настройки к началу. Закрытые настройки в следующий раз откроются сверху.
    fn scroll_page(&mut self, open: bool, window: &mut Window) {
        const TIME: f32 = 0.22;
        if !open {
            self.to_top = None;
            self.page_scroll.set_offset(Default::default());
        } else if let Some((start, from)) = self.to_top {
            let left = (1.0 - start.elapsed().as_secs_f32() / TIME).max(0.0);
            self.page_scroll.set_offset(gpui::point(px(0.0), from * left.powi(3)));
            if left > 0.0 {
                window.request_animation_frame();
            } else {
                self.to_top = None;
            }
        }
    }

    /// Предлагает новую сборку, когда на экране терминал и поверх него ничего не открыто.
    fn offer_update(&mut self, page: bool) {
        let busy = page || self.drawer_open || self.radial.is_some() || self.window_focus.is_some() || !matches!(self.modal, ModalState::None);
        let offer = {
            let mut c = lock(&self.core);
            if busy || c.editor.is_some() { None } else { c.offer.take() }
        };
        if let Some(news) = offer {
            self.modal = ModalState::Update(news);
            self.sync_route();
        }
    }

    /// Меню закрывшегося сеанса убирает, а подписи списка обновляет не чаще раза в секунду.
    fn refresh_sessions(&mut self) {
        if let ModalState::SessionMenu(id) | ModalState::ConfirmClose(id) | ModalState::RenameSession { session_id: id, .. } = self.modal {
            if lock(&self.core).sessions.by_id(id).is_none() {
                self.modal = ModalState::None;
                self.sync_route();
            }
        }
        let mut c = lock(&self.core);
        let shown = self.drawer_open || self.drawer_drag.is_some() || matches!(self.modal, ModalState::ChooseSplit { .. });
        if !shown {
            self.described = None;
        } else if self.described.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            self.described = Some(Instant::now());
            c.sessions.iter_mut().for_each(|s| s.describe());
        }
    }

    fn props(&self) -> ChromeProps {
    let _p = prof::scope("ui.props");
        let c = lock(&self.core);
        let m = c.mods;
        let state_of = |name: &str| -> ModState {
            match name {
                "CTRL" => m.ctrl,
                "ALT" => m.alt,
                "SHIFT" => m.shift,
                "FN" => m.fn_mod,
                _ => ModState::Off,
            }
        };
        let extra_keys = c
            .config
            .extra_keys
            .iter()
            .map(|row| {
                row.iter()
                    .map(|k| {
                        let st = state_of(&k.key.to_uppercase());
                        UiExtraKey {
                            label: if c.config.all_caps { k.display.to_uppercase() } else { k.display.clone() },
                            popup_label: k.popup.as_ref().map(|p| p.display.clone()),
                            active: st.is_active(),
                            locked: st.is_locked(),
                        }
                    })
                    .collect()
            })
            .collect();
        let modal = match &self.modal {
            ModalState::RenameSession { session_id, .. } => ModalState::RenameSession {
                session_id: *session_id,
                buffer: c.rename.clone(),
            },
            other => other.clone(),
        };
        let mut sessions = c.sessions.views();
        if let Some(panes) = c.panes.as_ref() {
            for entry in &mut sessions {
                entry.pane_badge = panes.session_badge(entry.id);
                entry.pane_id = panes.pane_for_session(entry.id);
            }
        }
        let (pane_count, focused_pane_id) = c
            .panes
            .as_ref()
            .map(|p| (p.count(), p.focused_id()))
            .unwrap_or((1, 0));
        ChromeProps {
            dark_theme: self.dark,
            drawer_open: self.drawer_open,
            drawer_drag_offset: self.drawer_drag,
            sessions,
            toolbar_visible: self.toolbar_shown(),
            toolbar_nav_visible: self.nav_visible,
            glass_keys: self.glass_keys,
            toolbar_page: self.page,
            extra_keys,
            macros: c
                .macros()
                .items
                .iter().enumerate()
                .map(|(i, m)| UiMacroItem { name: m.name.clone(), mode: m.mode, active: c.player.active(i) })
                .collect(),
            text_input_buffer: c.text_buf.clone(),
            text_input_focused: c.route == Route::TextInput,
            text_input_sel: c.text_sel,
            text_input_menu: c.text_menu && c.route == Route::TextInput,
            has_selection: c.sessions.active().is_some_and(|s| s.selection.is_some()),
            current_pid: c.sessions.active().filter(|s| s.running && s.pid > 0).map(|s| s.pid),
            font_size: self.font_size,
            keep_screen_on: self.keep_screen_on,
            wake_lock_held: c.wake_lock,
            hud: self.hud,
            split_disabled: c.config.split_screen_disabled,
            pane_count,
            focused_pane_id,
            modal,
        }
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(state) = &self.setup {
            return self.setup_view(state, cx);
        }
        if !cfg!(test) {
            wayland::start(&self.core, window.scale_factor());
        }
        wayland::free_unused(window);
        let full = self.sync_windows();
        self.take_shared();
        if std::mem::take(&mut lock(&self.core).reload) {
            self.handle(UiCommand::ReloadConfig, cx);
        }
        let weak = cx.entity().downgrade();
        let w1 = weak.clone();
        let on_cmd: CommandSink = Rc::new(move |cmd, _window, app| {
            let _ = w1.update(app, |this, cx| this.handle(cmd, cx));
        });
        let w2 = weak.clone();
        let on_action: Rc<dyn Fn(CanvasAction, &mut Window, &mut App)> =
            Rc::new(move |action, _window, app| {
                let _ = w2.update(app, |this, cx| this.canvas_action(action, cx));
            });

        if self.bench_until.is_some_and(|t| Instant::now() < t) {
            window.request_animation_frame();
        }
        if self.bench_until.is_some() && self.bench_scene == "blank" {
            return div().size_full().bg(rgb(0x101216)).into_any_element();
        }
        if self.bench_until.is_some() && (self.bench_scene.starts_with("rr") || self.bench_scene.starts_with("bb")) {
            // rrN: только скругление; bbN: только граница.
            let rounded = self.bench_scene.starts_with("rr");
            let n: usize = self.bench_scene[2..].parse().unwrap_or(1);
            let mut d = div().size_full().relative().bg(rgb(0x101216));
            for i in 0..n {
                let mut l = div().absolute().top(px(8.0 + i as f32)).left(px(8.0)).right(px(8.0)).bottom(px(8.0)).bg(gpui::rgba(0x40608040));
                if rounded { l = l.rounded(px(24.0)); } else { l = l.border_1().border_color(gpui::rgba(0x80a0c0ff)); }
                d = d.child(l);
            }
            return d.into_any_element();
        }
        if self.bench_until.is_some() && (self.bench_scene.starts_with("fgrid") || self.bench_scene.starts_with("ogrid")) {
            // fgridN / ogridN: N карточек подряд на весь экран (как настройки): плоскими кусками / обычным скруглённым квадом.
            let fast = self.bench_scene.starts_with("fgrid");
            let n: usize = self.bench_scene[5..].parse().unwrap_or(1);
            let bg = gpui::rgb(0x1e2025);
            let line = gpui::rgba(0xffffff22);
            let mut d = div().size_full().bg(rgb(0x101216)).flex().flex_col().gap(px(8.0)).p(px(8.0));
            for _ in 0..n {
                let mut c = div().flex_1().w_full().relative();
                if fast {
                    c = c.child(fastcard::decor(bg.into(), line.into(), 16.0, 1.0));
                } else {
                    c = c.bg(bg).border_1().border_color(line).rounded(px(16.0));
                }
                d = d.child(c);
            }
            return d.into_any_element();
        }
        if self.bench_until.is_some() && (self.bench_scene.starts_with("fast") || self.bench_scene.starts_with("opq")) {
            // fastN: карточки плоскими кусками; opqN: те же карточки обычным скруглённым прямоугольником.
            let fast = self.bench_scene.starts_with("fast");
            let n: usize = self.bench_scene[if fast { 4 } else { 3 }..].parse().unwrap_or(1);
            let bg = gpui::rgb(0x1e2025);
            let line = gpui::rgba(0xffffff22);
            let mut d = div().size_full().relative().bg(rgb(0x101216));
            for i in 0..n {
                let mut c = div().absolute().top(px(8.0 + i as f32)).left(px(8.0)).right(px(8.0)).bottom(px(8.0)).relative();
                if fast {
                    c = c.child(fastcard::decor(bg.into(), line.into(), 16.0, 1.0));
                } else {
                    c = c.bg(bg).border_1().border_color(line).rounded(px(16.0));
                }
                d = d.child(c);
            }
            return d.into_any_element();
        }
        if self.bench_until.is_some() && self.bench_scene.starts_with("round") {
            let n: usize = self.bench_scene[5..].parse().unwrap_or(1);
            let mut d = div().size_full().relative().bg(rgb(0x101216));
            for i in 0..n {
                d = d.child(
                    div().absolute().top(px(8.0 + i as f32)).left(px(8.0)).right(px(8.0)).bottom(px(8.0))
                        .rounded(px(24.0)).border_1().border_color(gpui::rgba(0x80a0c0ff))
                        .bg(gpui::rgba(0x40608040)),
                );
            }
            return d.into_any_element();
        }
        if self.bench_until.is_some() && self.bench_scene == "text" {
            let mut d = div().size_full().bg(rgb(0x101216)).flex().flex_col().text_size(px(14.0)).text_color(rgb(0xe0e0e0));
            for i in 0..70 {
                d = d.child(format!("{i:02} Привет, мир! The quick brown fox jumps over the lazy dog 0123456789 ~/god-termux $ ls -la"));
            }
            return d.into_any_element();
        }
        if self.bench_until.is_some() && self.bench_scene.starts_with("layers") {
            // Диагностика: N полноэкранных полупрозрачных слоёв (цена заполнения).
            let n: usize = self.bench_scene[6..].parse().unwrap_or(1);
            let mut d = div().size_full().relative().bg(rgb(0x101216));
            for i in 0..n {
                d = d.child(div().absolute().top_0().left_0().size_full().bg(gpui::rgba(0x40608040 + ((i as u32) & 3))));
            }
            return d.into_any_element();
        }
        let t0 = Instant::now();
        if let Some(prev) = self.last_render.replace(t0) {
            // Ритм кадров считаем только внутри непрерывного движения (прокрутка, инерция): два коротких интервала подряд.
            let gap = t0.duration_since(prev).as_secs_f32() * 1000.0;
            if gap < 100.0 && self.last_gap_ms < 100.0 {
                prof::record("frame.в движении", Duration::from_secs_f32(gap / 1000.0));
            }
            self.last_gap_ms = gap;
        }
        let vp = window.viewport_size();
        self.viewport = (vp.width.into(), vp.height.into());
        self.android_keyboard(jni_bridge::insets_px().2 > 0);
        self.sync_keyboard(cx);
        self.scale = window.scale_factor();
        let w3 = weak.clone();
        let on_page: PageSink = Rc::new(move |cmd, _window, app| {
            let _ = w3.update(app, |this, cx| this.handle_page(cmd, cx));
        });
        {
            let c = lock(&self.core);
            if c.editor.is_some() {
                let (ins, form) = (clear_corners(window), c.in_form());
                drop(c);
                let eff = ins.effective();
                let keys = if form { self.form_keyboard(eff, vp.width, vp.height) } else { None };
                if keys.is_none() {
                    softkeys::place(None, self.low(), false);
                }
                let (keys, high) = keys.map_or((None, px(0.0)), |(keys, high)| (Some(keys), high));
                let c = lock(&self.core);
                let Some(editor) = &c.editor else { return div().into_any_element() };
                let page = macro_ui::render(editor, &self.macro_view, &ThemePalette::for_mode(self.dark), ins.safe_area.top, eff.bottom + high, on_cmd);
                return div().size_full().relative().child(page).children(keys).into_any_element();
            }
        }
        // Пока открыт терминал, данные страниц не копируются.
        let mut page_data = {
            let c = lock(&self.core);
            if c.pages.kind.is_some() { c.pages.clone() } else { PageData::default() }
        };
        if matches!(page_data.kind, Some(pages::PageKind::Mods | pages::PageKind::Mod | pages::PageKind::Repos)) {
            let c = lock(&self.core);
            page_data.mods = c.mod_host.view(&c.ui);
        }
        if matches!(page_data.kind, Some(pages::PageKind::Settings | pages::PageKind::Update | pages::PageKind::Rakit)) {
            let c = lock(&self.core);
            page_data.settings = pages::SettingsInfo {
                sessions: c.sessions.len(),
                font_size: self.font_size,
                dark: self.dark,
                wake_lock: c.wake_lock,
                keep_screen: self.keep_screen_on,
                status_bar: self.status_bar,
                nav_bar: self.nav_bar,
                glass_keys: self.glass_keys,
                own_keyboard: self.own_keyboard,
                keys_look: c.ui.keys_look,
                toolbar_nav: self.nav_visible,
                show_pane_titles: self.show_pane_titles,
                profiler: self.hud,
                language: c.ui.language,
                updates: c.ui.updates,
                snow: c.ui.snow,
                gpu_driver: gpu_driver::status().map(|status| (c.ui.gpu_driver == Some(true), status)),
                ..page_data.settings
            };
            if gpu_driver::opening() {
                c.repaint();
            }
        }
        self.refresh_sessions();
        self.offer_update(page_data.kind.is_some());
        let props = self.props();
        let theme = ThemePalette::for_mode(self.dark);
        let bare_top = window.insets().safe_area.top;
        let ins = clear_corners(window);
        let eff = ins.effective();
        let page_open = page_data.kind.is_some();
        let (form_keys, form_high) = self.form_keyboard(eff, vp.width, vp.height).map_or((None, px(0.0)), |(keys, high)| (Some(keys), high));
        // Ниже этого места страницу и окно закрыла бы клавиатура.
        let form_bottom = eff.bottom + form_high;
        let form = form_keys.is_some();
        self.scroll_page(page_open, window);
        if page_data.kind != Some(pages::PageKind::Rakit) {
            rakit_page::free(window, cx);
        }
        if page_data.kind != Some(pages::PageKind::Update) && !matches!(self.modal, ModalState::Update(_)) {
            news_view::free(window, cx);
        }
        let widgets = widgets::enabled() && !page_open && !full;
        if widgets {
            let scale = window.scale_factor().max(0.01);
            let hole = jni_bridge::camera_px().filter(|_| !self.status_bar);
            let camera = hole.and_then(|h| {
                let [start, end, height] = h.map(|v| v as f32 / scale);
                widgets::Camera::new(start, end, height, vp.width.as_f32())
            });
            // Полоска у самого верха экрана: её края под закруглениями, а сама она остаётся на месте.
            let radii = jni_bridge::corners_px().map(|r| r as f32 / scale);
            let from = if camera.is_some() { 0.0 } else { bare_top.as_f32() } + widgets::CHIP_TOP;
            let corners = [radii[0], radii[1]].map(|r| corner_inset(r, from).ceil());
            widgets::set_screen(widgets::Screen { camera, sides: [eff.left.as_f32(), eff.right.as_f32()], corners });
        } else {
            widget_view::hide(window, cx);
        }
        // All pages cover the viewport with an opaque background and occlude input.
        // Keep the modal, radial menu and profiler above them.
        static UNDERLAY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let show_terminal = !page_open || *UNDERLAY.get_or_init(|| {
            prof::conf("underlay").as_deref() == Some("1")
        });

        if self.hud && !self.prof_paused {
            self.prof_rows = prof::snapshot();
        }
        let w4 = weak.clone();
        let on_prof: prof::ProfSink = Rc::new(move |cmd, _w, app| {
            let _ = w4.update(app, |this, cx| {
                match cmd {
                    prof::ProfCmd::Reset => prof::reset(),
                    prof::ProfCmd::TogglePause => this.prof_paused = !this.prof_paused,
                    prof::ProfCmd::ToggleOpen => this.prof_open = !this.prof_open,
                    prof::ProfCmd::ToggleSync => {
                        this.prof_sync = !this.prof_sync;
                        gpui_wgpu::SYNC_GPU.store(this.prof_sync, std::sync::atomic::Ordering::Relaxed);
                    }
                    prof::ProfCmd::Close => {
                        this.hud = false;
                        prof::watch(false);
                        this.prof_sync = false;
                        gpui_wgpu::SYNC_GPU.store(false, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                cx.notify();
            });
        });
        let panel = self.hud.then(|| {
            let view = prof::View {
                rows: &self.prof_rows,
                paused: self.prof_paused,
                open: self.prof_open,
                sync: self.prof_sync,
                area: gpui::Bounds {
                    origin: gpui::point(px(0.), ins.safe_area.top),
                    size: gpui::size(vp.width, vp.height - ins.safe_area.top - eff.bottom),
                },
                float: self.prof_float.clone(),
            };
            prof::render_panel(view, on_prof)
        });
        let tree = div()
            .size_full()
            .relative()
            .when(show_terminal, |root| {
                let w_split = weak.clone();
                let on_split: SplitSink = Rc::new(move |act, _window, app| {
                    let _ = w_split.update(app, |this, cx| this.split_action(act, cx));
                });

                let modal_open = !matches!(self.modal, ModalState::None);
                if modal_open || self.drawer_open || page_open || props.pane_count <= 1 {
                    self.pane_drag = None;
                    self.divider_preview = None;
                }
                let (palette, bg, split_disabled, pane_meta, mut tree) = {
                    let c = lock(&self.core);
                    let palette = c.config.palette.clone();
                    let bg = palette.bg;
                    let tree = match &c.panes {
                        Some(panes) if full => SplitNode::leaf(panes.focused_id()),
                        Some(panes) => panes.tree.clone(),
                        None => SplitNode::leaf(0),
                    };
                    let meta: Vec<_> = tree.leaf_ids().into_iter().map(|pane_id| {
                        let (sess, color, focused) = if let Some(panes) = &c.panes {
                            (panes.session_of(pane_id).and_then(|id| c.sessions.by_id(id)),
                             panes.color_of(pane_id), pane_id == panes.focused_id())
                        } else {
                            (c.sessions.active(), 0x4FC3F7, true)
                        };
                        let title = sess.and_then(|s| props.sessions.iter().find(|e| e.id == s.id))
                            .map(|e| format!("{}  {}", e.index + 1, e.name))
                            .unwrap_or_else(|| "bash".to_string());
                        (pane_id, title, color, focused, c.config.cursor_style, sess.and_then(|s| s.window.clone()).map(|mut w| {
                            w.settings = c.ui.windows;
                            w
                        }))
                    }).collect();
                    (palette, bg, c.config.split_screen_disabled, meta, tree)
                };
                // Closing a session can remove its pane without going through ClosePane.
                self.pane_caches.retain(|id, _| tree.contains_leaf(*id));
                self.pane_targets.retain(|id, _| tree.contains_leaf(*id));
                if let Some((path, ratio)) = &self.divider_preview {
                    tree.set_ratio_at_path(path, *ratio);
                }
                let can_split = pane_meta.len() < MAX_PANES && !split_disabled;
                let focused_window = pane_meta.iter().find_map(|(_, _, _, focused, _, w)| w.as_ref().filter(|_| *focused));
                let own_keys = softkeys::shown() && !page_open && !form;
                let bottom_bar = match focused_window {
                    // На своей клавиатуре уже есть всё, что было на панели.
                    _ if page_open || own_keys => None,
                    Some(_) if self.bar_hidden => {
                        let show = UiCommand::Window(wayland::WindowCommand::Bar);
                        Some(render_show_strip(tr("▲  Показать кнопки", "▲  Show buttons"), show, &theme, on_cmd.clone()).into_any_element())
                    }
                    Some(w) => {
                        let open = wayland::Open {
                            panel: self.window_panel,
                            macros: self.page == ToolbarPage::Macros,
                            keyboard: jni_bridge::insets_px().2 > 0 || softkeys::shown(),
                            full,
                        };
                        Some(wayland::window_bar(w, open, &theme, &on_cmd).into_any_element())
                    }
                    None if !self.toolbar_visible => {
                        let strip = render_show_strip(tr("▲  Показать клавиши", "▲  Show keys"), UiCommand::ShowToolbar, &theme, on_cmd.clone());
                        Some(strip.into_any_element())
                    }
                    None => None,
                };
                let margin = if full { 0.0 } else { 3.0 };
                let sides = (eff.left.max(px(margin)), eff.right.max(px(margin)));
                let low = self.low();
                // Терминал и окно программы под прозрачными клавишами идут до низа экрана. Нижней из нескольких
                // панелей нужно всё её место, поэтому там клавиши обычные, как и кнопки самого окна.
                let (alone, glass) = match &pane_meta[..] {
                    _ if page_open => (false, false),
                    [one] => match &one.5 {
                        None => (true, self.glass_keys),
                        Some(w) => [own_keys && w.settings.glass.unwrap_or(self.glass_keys); 2].into(),
                    },
                    _ => (false, false),
                };
                let window_under = glass && pane_meta[0].5.is_some();
                let keys_theme = if glass { theme.glass(palette.bg, palette.fg) } else { theme };
                // Сквозь прозрачные клавиши виден терминал, поэтому их тема берётся от него.
                let light = |v: u32| (v >> 16 & 255) + (v >> 8 & 255) + (v & 255) > 382;
                let keys_dark = if glass && !window_under { !light(palette.bg) } else { self.dark };
                let own_skin = own_keys.then(|| softkeys::Skin::new(keys_dark, glass.then(|| lock(&self.core).ui.keys_look)));
                let keys_back = match &own_skin {
                    Some(skin) => skin.back,
                    None if glass => keys_theme.scrim.into(),
                    None => theme.bg.into(),
                };
                let panel = ui_chrome::toolbar_height(&props, low) + if bottom_bar.is_some() { ui_chrome::SHOW_STRIP } else { 0.0 };
                // Непрозрачной панели терминал уступает место, а клавиатура всегда ложится поверх.
                let room = if alone && !glass { panel } else { 0.0 };
                let line = if own_keys { softpanel::height(&lock(&self.core), low) } else { 0.0 };
                let keys_height = if own_keys { softkeys::height(low) + line } else { 0.0 };
                let bar = if own_keys { keys_height } else { panel };
                let cover = (alone && bar > 0.0).then(|| vp.height - eff.bottom - px(bar));
                let free = own_keys && !modal_open && !self.drawer_open && self.radial.is_none() && !(widgets && widget_view::is_open());
                if !form {
                    softkeys::place(free.then(|| {
                        let at = gpui::point(sides.0, vp.height - eff.bottom - px(keys_height - line));
                        (gpui::Bounds::new(at, gpui::size(vp.width - sides.0 - sides.1, px(keys_height - line))), self.core.clone())
                    }), low, false);
                }
                let mut pane_specs = Vec::with_capacity(pane_meta.len());
                for (pane_id, title, color, focused, cursor_style, app_window) in pane_meta {
                    let (cache, target) = self.ensure_pane_handles(pane_id);
                    pane_specs.push(PaneRenderSpec {
                        pane_id,
                        title,
                        color,
                        focused,
                        target,
                        cache,
                        paint_input: TerminalPaintInput {
                            pane_id,
                            focused,
                            font_size: self.font_size,
                            font_gen: self.font_gen,
                            custom_font: self.custom_font.clone(),
                            palette: palette.clone(),
                            cursor_style,
                            cursor_blink_on: focused && self.blink_on,
                            defer_resize: self.divider_preview.is_some(),
                            drawer_open: self.drawer_open,
                            modal_open,
                            theme: theme.clone(),
                            cover,
                            glass,
                        },
                        window: app_window,
                    });
                }

                let workspace = render_split_workspace(
                    SplitWorkspaceProps {
                        panes: pane_specs,
                        tree,
                        show_titles: self.show_pane_titles,
                        can_split,
                        drag: self.pane_drag.clone(),
                        bounds_out: self.split_bounds.clone(),
                        modal_or_drawer_open: modal_open || self.drawer_open,
                    },
                    on_action,
                    on_cmd.clone(),
                    on_split,
                );

                let hidden_window = lock(&self.core).hidden_window();
                let content_top = if widgets { widget_view::place(bare_top).1 } else { ins.safe_area.top };
                let keys = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .map(|d| {
                        // Меню правки стоит над панелькой клавиатуры, а не поверх её вкладок.
                        let edit = own_keys.then(|| lock(&self.core).edit_menu()).flatten();
                        match edit {
                            Some(what) => d.child(ui_chrome::render_edit_menu(&theme, what, |c| UiCommand::Tool(softpanel::Tool::Edit(c)), on_cmd.clone())),
                            None if props.has_selection && own_keys => d.child(render_selection_bar(&theme, ui_chrome::BAR_LIFT, on_cmd.clone())),
                            None if props.has_selection && !props.toolbar_visible => d.child(render_selection_bar(&theme, px(0.0), on_cmd.clone())),
                            None => d,
                        }
                    })
                    .when(!own_keys, |d| d.child(render_toolbar(&props, &keys_theme, low, sides, on_cmd.clone())))
                    .children(bottom_bar)
                    .children(own_skin.map(|skin| {
                        let line = softpanel::dock(&self.core, &props, &skin, low, &on_cmd);
                        let panel = softpanel::instead_of_letters(&self.core, &props, &skin, low, &on_cmd);
                        div().w_full().flex().flex_col().children(line).child(softkeys::render(&self.core, &skin, low, panel))
                    }));
                let (flow, over) = if alone { (None, Some(keys)) } else { (Some(keys), None) };
                let handle_end = eff.bottom + px(keys_height);
                root.bg(rgb(bg))
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .pt(content_top)
                            .pb(eff.bottom + px(room))
                            .pl(sides.0)
                            .pr(sides.1)
                            .child(div().flex_1().min_h_0().w_full().when(!page_open, |d| d.child(workspace)))
                            .children(flow),
                    )
                    .children(over.map(|keys| div().absolute().left_0().right_0().bottom_0().pb(eff.bottom).flex().flex_col().bg(keys_back).pl(sides.0).pr(sides.1).child(keys)))
                    .when(!props.drawer_open && !props.has_selection && !full, |d| {
                        d.child(render_drawer_handle(&theme, ins.safe_area.top, handle_end, eff.left, on_cmd.clone()))
                    })
                    .when(!props.drawer_open && !props.has_selection && hidden_window, |d| {
                        d.child(render_window_handle(&theme, ins.safe_area.top, eff.bottom, eff.right, on_cmd.clone()))
                    })
                    .when(widgets, |d| d.child(widget_view::render(&self.core, self.dark, gpui::Edges { top: bare_top, ..eff }, on_page.clone())))
                    .child(render_drawer(
                        &props,
                        &theme,
                        ins.safe_area.top,
                        eff.bottom,
                        eff.left,
                        on_cmd.clone(),
                    ))
            })
            .children(pages::render_page(
                &page_data,
                self.dark,
                &self.page_scroll,
                gpui::Edges { top: ins.safe_area.top, bottom: form_bottom, ..eff },
                on_page,
            ))
            .when(!matches!(props.modal, ModalState::None), |root| {
                // Restrict scrollable menus to the part of the screen above the IME.
                root.child(
                    div()
                        .absolute()
                        .top(ins.safe_area.top)
                        .bottom(form_bottom)
                        .left(eff.left)
                        .right(eff.right)
                        .child(render_modal(&props, &theme, on_cmd)),
                )
            })
            .children(form_keys)
            .children(self.radial.as_ref().map(|r| render_radial(r, &theme)))
            .children(panel)
            .into_any_element();
        prof::record("ui.render", t0.elapsed());
        if let Some(at) = self.input_at.take() {
            // Время от касания до начала перерисовки (без показа кадра на экране).
            prof::record("lat.ввод→кадр", t0.duration_since(at));
        }
        tree
    }
}

/// На сколько закругление угла радиусом `r` заходит внутрь экрана на расстоянии `at` от соседнего края.
fn corner_inset(r: f32, at: f32) -> f32 {
    if at >= r { 0.0 } else { r - (r * r - (r - at).powi(2)).sqrt() }
}
/// Отступы Android, при которых и закругления экрана ничего не срезают. Панели Android обычно уже
/// закрывают углы, поэтому добавка появляется, когда они спрятаны.
fn clear_corners(window: &Window) -> gpui::WindowInsets {
    // Клавиши и строки сами начинаются не вплотную к краю и закруглены.
    const FREE: f32 = 8.0;
    let mut ins = window.insets();
    let scale = window.scale_factor().max(0.01);
    let [top_left, top_right, bottom_right, bottom_left] = jni_bridge::corners_px().map(|r| r as f32 / scale);
    let (left, right) = (ins.safe_area.left.as_f32() + FREE, ins.safe_area.right.as_f32() + FREE);
    let need = |l: f32, r: f32| px(corner_inset(l, left).max(corner_inset(r, right)).ceil().min(28.0));
    ins.safe_area.top = ins.safe_area.top.max(need(top_left, top_right));
    ins.safe_area.bottom = ins.safe_area.bottom.max(need(bottom_left, bottom_right));
    ins
}

#[no_mangle]
fn android_main(app: android_activity::AndroidApp) {
    // Ждёт, пока прошлое окно этого же процесса доработает, и держит платформу до выхода.
    let _turn = jni::begin_activity();
    let _ = gpui_mobile::PROBE.set(prof::record);
    let _ = gpui_wgpu::PROBE.set(prof::record);
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("TerminalDemo")
            .with_max_level(log::LevelFilter::Info),
    );
    jni::install_panic_hook();
    let (tx, rx) = async_channel::bounded(1);
    let home = app.internal_data_path();
    // Fail closed if a standalone build lacks assets or has an unsupported data path.
    let standalone = home.as_ref().is_some_and(|p| !p.ends_with("dev.godtermux.rust/files"))
        || app.asset_manager().open(c"termux/manifest.json").is_some();
    paths::init(standalone, home.as_deref());
    let _ = gpui_wgpu::CONFIG.set(std::path::Path::new(&paths::paths().config).join("gpui-gfx.conf"));
    let home = home.unwrap_or_else(|| "/data/data/dev.godtermux.rust/files".into());
    let mut started = false;
    let core = CORE.get_or_init(|| {
        started = true;
        let ui = state::State::load().ui;
        i18n::set(ui.language);
        Arc::new(Mutex::new(Core {
            sessions: SessionManager::new(),
            panes: None,
            split_bounds: Arc::new(Mutex::new(SplitRect::new(0.0, 0.0, 360.0, 640.0))),
            config: TermuxConfig::load(),
            player: Default::default(),
            talk: Default::default(),
            calc: Default::default(),
            dock_tab: Default::default(),
            dock_full: false,
            editor: None,
            mods: ModifiersState::default(),
            last_tap: [0; 4],
            repaint: tx.clone(),
            home,
            route: Route::Terminal,
            window_keys: Vec::new(),
            text_buf: String::new(),
            text_sel: (0, 0),
            text_menu: false,
            rename: Default::default(),
            rename_id: 0,
            form_done: false,
            wake_lock: false,
            quit: false,
            pages: PageData::default(),
            ui,
            saved: None,
            shared: true,
            reload: false,
            back: false,
            fullscreen: false,
            offer: None,
            mod_host: Default::default(),
        }))
    }).clone();
    if !started {
        // Язык телефона мог смениться.
        i18n::set(lock(&core).ui.language);
        lock(&core).reopen(tx.clone());
    }
    update::auto(&core);
    mods::start(&core);
    gpu_driver::start(&app, &core);
    let (blink_ms, alive) = {
        let c = lock(&core);
        (c.config.cursor_blink_ms, !c.sessions.is_empty())
    };
    log::info!("окно: {}", if alive { "сеансы продолжаются" } else { "сеансов ещё нет" });

    {
        let c_repaint = tx.clone();
        let c_text = core.clone();
        let c_key = core.clone();
        let c_service = core.clone();
        jni_bridge::register_callbacks(
            move || {
                let _ = c_repaint.try_send(());
            },
            move |event| lock(&c_text).ime_event(event),
            move |key, window| {
                let mut core = lock(&c_key);
                if window { core.window_key(key) } else { core.hardware_key(key) }
            },
            move |kind| {
                if kind == 1 {
                    let mut c = lock(&c_service);
                    c.release_window_keys();
                    c.player.stop();
                    c.save_state();
                    c.repaint();
                } else if kind == jni_bridge::SHARED || kind == jni_bridge::RELOAD {
                    let mut c = lock(&c_service);
                    if kind == jni_bridge::SHARED { c.shared = true } else { c.reload = true }
                    c.repaint();
                } else if kind == jni_bridge::STORAGE {
                    if let Err(e) = state::link_storage(Path::new(&paths::paths().home)) {
                        log::error!("~/storage: {e}");
                    }
                    pages::refresh(&c_service);
                } else if kind == 0 {
                    let mut c = lock(&c_service);
                    c.save_state();
                    c.quit = true;
                    c.sessions.kill_all();
                    c.repaint();
                }
            },
        );
    }

    let _platform = jni::init_platform(&app);
    let shared = jni::shared_platform().expect("platform");
    let platform = platform_wrap::TerminalPlatform::wrap(shared.into_rc());
    let run_core = core.clone();
    Application::with_platform(platform).run(move |cx| {
        let sink = run_core.clone();
        gpui_mobile::set_text_input_callback(Some(Box::new(move |s: &str| {
            lock(&sink).commit_text(s);
        })));
        if !standalone && !alive {
            start_session(&run_core, 24, 80);
        }
        let window_core = run_core.clone();
        let window = cx.open_window(WindowOptions::default(), move |_, cx| {
            cx.new(|cx| {
                cx.spawn(async move |weak, cx| {
                    while rx.recv().await.is_ok() {
                        let update = |root: &mut Root, cx: &mut Context<Root>| {
                            let back = std::mem::take(&mut lock(&root.core).back);
                            if back && !root.back(cx) {
                                jni_bridge::leave();
                            }
                            cx.notify();
                        };
                        if weak.update(cx, update).is_err() {
                            break;
                        }
                    }
                })
                .detach();
                cx.spawn(async move |weak, cx| loop {
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    if weak
                        .update(cx, |t: &mut Root, cx| {
                            if t.hud && !t.prof_paused {
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                })
                .detach();
                if blink_ms > 0 {
                    cx.spawn(async move |weak, cx| loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(blink_ms))
                            .await;
                        if weak
                            .update(cx, |t: &mut Root, cx| {
                                t.blink_on = !t.blink_on;
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                    })
                    .detach();
                }
                if prof::conf("bench").as_deref() == Some("1") {
                    let secs: u64 = prof::conf("bench_secs").and_then(|v| v.parse().ok()).unwrap_or(5);
                    let core2 = window_core.clone();
                    cx.spawn(async move |weak, cx| {
                        cx.background_executor().timer(Duration::from_secs(4)).await;
                        let _ = weak.update(cx, |t: &mut Root, cx| {
                            t.bench_scene = prof::conf("scene").unwrap_or_else(|| "settings".into());
                            if t.bench_scene == "settings" {
                                pages::open(&core2, pages::PageKind::Settings);
                            }
                            match t.bench_scene.as_str() {
                                "drawer" => t.handle(UiCommand::OpenDrawer, cx),
                                "modal" => t.handle(UiCommand::OpenHelp, cx),
                                _ => {}
                            }
                            prof::reset();
                            prof::set_enabled(true);
                            t.bench_until = Some(Instant::now() + Duration::from_secs(secs));
                            cx.notify();
                        });
                        for i in 0..secs + 1 {
                            cx.background_executor().timer(Duration::from_secs(1)).await;
                            let rows = prof::snapshot();
                            let pick = |n: &str| {
                                rows.iter()
                                    .find(|r| r.name.starts_with(n))
                                    .map(|r| format!("{:.1}/с ср {:.1} макс {:.1}", r.per_sec, r.avg_ms, r.max_ms))
                                    .unwrap_or_else(|| "-".into())
                            };
                            log::info!(
                                "BENCH t={i} frame[{}] present[{}] acquire[{}] render[{}] gpuwait[{}] timestamp[{}] ui.render[{}]",
                                pick("gpui.frame"),
                                pick("gpu.3"),
                                pick("gpu.1"),
                                pick("gpu.2 render"),
                                pick("gpu.2b"),
                                pick("gpu.2c"),
                                pick("ui.render"),
                            );
                        }
                        let _ = weak.update(cx, |t: &mut Root, cx| {
                            t.bench_until = None;
                            prof::set_enabled(false);
                            cx.notify();
                        });
                        log::info!("BENCH done");
                    })
                    .detach();
                }
                let mut root = Root::new(window_core);
                if alive {
                    root.started();
                } else if standalone {
                    root.begin_setup(app, cx);
                }
                root
            })
        });
        cx.spawn(async move |_| window.await.expect("terminal window")).detach();
    });
    // Сеансы остаются: их держит служба, пока не нажат «Выход».
    lock(&core).save_state();
}

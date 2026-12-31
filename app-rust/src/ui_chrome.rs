//! GPUI-хром интерфейса `god-termux` по спецификации `SPEC-UI.md`.

use crate::i18n::tr;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, div, px, AnyElement, App, ClickEvent, DispatchPhase, ElementId, FontWeight,
    HitboxBehavior, Hsla, InteractiveElement, IntoElement, LongPressEvent, ParentElement, Pixels,
    SharedString, StatefulInteractiveElement, Styled, TouchDragEvent, TouchPhase, Window,
};

use crate::icons::{
    icon_backspace, icon_chevron_left, icon_chevron_right, icon_control, Control, icon_pane_close, icon_settings, icon_split,
};
use crate::draft_field::{self, DraftCommand};
use crate::pages::PageKind;
use crate::{macro_editor::Action as Edit, macro_player::Trigger, macros::Mode};
use crate::session::MAX_SESSIONS;
use crate::split::{SplitOrientation, MAX_PANES};
use crate::theme::ThemePalette;

const DRAWER_WIDTH_DP: f32 = 288.0;
const DRAWER_MARGIN_DP: f32 = 8.0;
const DRAWER_SPAN_DP: f32 = DRAWER_WIDTH_DP + DRAWER_MARGIN_DP * 2.0;
const TOOLBAR_ROW_HEIGHT_DP: f32 = 37.5;
const EXTRA_KEY_POPUP_DRAG_UP_DP: f32 = 14.0;
const EXTRA_KEY_TAP_SLOP_DP: f32 = 40.0;

/// Описание одной кнопки на панели `ExtraKeys`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiExtraKey {
    pub label: String,
    pub popup_label: Option<String>,
    pub active: bool,
    pub locked: bool,
}

/// Описание кнопки макроса на странице `Macros`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiMacroItem {
    pub name: String,
    pub mode: Mode,
    pub active: bool,
}

/// Снимок строки сеанса для списка в шторке.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionEntryView {
    pub index: usize,
    pub id: u64,
    pub name: String,
    /// Программа и папка, см. `Session::describe`.
    pub about: String,
    /// Вкладка с окном программы, а не терминал.
    pub window: bool,
    pub active: bool,
    pub running: bool,
    pub exit_code: Option<i32>,
    /// Если сессия открыта в сплит-панели при `count > 1`: `(0-based индекс панели, 0xRRGGBB)`.
    pub pane_badge: Option<(usize, u32)>,
    pub pane_id: Option<u32>,
}

/// Текущая страница нижнего тулбара.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolbarPage {
    Macros = 0,
    ExtraKeys = 1,
    TextInput = 2,
}

/// Активное модальное окно или меню поверх терминала.
#[derive(Clone, Debug, PartialEq)]
pub enum ModalState {
    None,
    ContextMenu,
    SessionMenu(u64),
    /// В сеансе идёт программа, закрытие её остановит.
    ConfirmClose(u64),
    SelectUrlList {
        urls: Vec<String>,
    },
    SelectUrlAction {
        url: String,
    },
    ConfirmPaste {
        text: String,
    },
    RenameSession {
        session_id: u64,
        buffer: String,
    },
    NewSession,
    StyleDialog,
    HelpDialog,
    SplitMenu,
    Update(crate::update::News),
    WindowMenu(crate::wayland::Menu),
    ChooseSplit {
        pane_id: u32,
        orientation: SplitOrientation,
    },
}

/// Команды пользовательского интерфейса, передаваемые в корневую модель.
#[derive(Clone, Debug)]
pub enum UiCommand {
    Update,
    SkipUpdate(u64),
    SelectSession(u64),
    ShowOnly(u64),
    SwapWithActive(u64),
    NewSession,
    OpenNewSession,
    StartSession {
        kind: crate::pty::SessionKind,
        named: bool,
    },
    /// Закрывает сеанс сразу.
    CloseSession(u64),
    /// Закрывает сеанс, но спрашивает, если в нём идёт программа.
    AskClose(u64),
    AskClosePane(u32),
    OpenSessionMenu(u64),
    StartRenameSession(u64),
    ConfirmRenameSession,
    CancelModal,
    OpenDrawer,
    CloseDrawer,
    ToggleDrawer,
    ToggleKeyboard,
    Window(crate::wayland::WindowCommand),
    ToggleToolbarNav,
    ToggleGlassKeys,
    ToggleOwnKeyboard,
    /// Панель на месте букв своей клавиатуры, `None` — буквы.
    KeysPanel(Option<crate::softkeys::Tab>),
    /// Кнопка переводчика или калькулятора.
    Tool(crate::softpanel::Tool),
    ShowToolbar,
    SetToolbarPage(ToolbarPage),
    PressExtraKey {
        row: usize,
        col: usize,
        use_popup: bool,
    },
    Macro(usize, Trigger),
    StopMacros,
    EditMacros(Edit),
    Draft(DraftCommand),
    ClearTextInput,
    BackspaceTextInput,
    CopySelection,
    PasteRequest,
    ConfirmPaste(String),
    SelectAll,
    ClearSelection,
    OpenContextMenu,
    OpenUrlPicker,
    PickUrl(String),
    UrlCopy(String),
    UrlOpen(String),
    UrlShare(String),
    ShareTranscript,
    ShareSelection,
    ResetTerminal,
    KillCurrentProcess,
    ChangeFontSize(f32),
    ToggleDarkTheme,
    ReloadConfig,
    ToggleKeepScreenOn,
    ToggleStatusBar,
    ToggleNavBar,
    ToggleWakeLock,
    OpenStyle,
    OpenHelp,
    OpenSettings,
    OpenPage(PageKind),
    ToggleHud,
    ToggleGpuDriver,
    OpenSplitMenu,
    SplitPane {
        pane_id: u32,
        orientation: SplitOrientation,
    },
    PlaceSession {
        pane_id: u32,
        orientation: SplitOrientation,
        session: Option<u64>,
    },
    ClosePane(u32),
    SwapFocusedPane,
    TogglePaneTitles,
    QuitApp,
}

/// Снимок состояния UI-хрома, передаваемый в функции рендера.
#[derive(Clone, Debug)]
pub struct ChromeProps {
    pub dark_theme: bool,
    pub drawer_open: bool,
    pub drawer_drag_offset: Option<f32>,
    pub sessions: Vec<SessionEntryView>,
    pub toolbar_visible: bool,
    pub toolbar_nav_visible: bool,
    pub glass_keys: bool,
    pub toolbar_page: ToolbarPage,
    pub extra_keys: Vec<Vec<UiExtraKey>>,
    pub macros: Vec<UiMacroItem>,
    pub text_input_buffer: String,
    /// Черновик принимает ввод: открыта его страница и клавиатура на экране.
    pub text_input_focused: bool,
    /// Выделение в байтах; одинаковые концы — курсор.
    pub text_input_sel: (usize, usize),
    pub text_input_menu: bool,
    pub has_selection: bool,
    pub current_pid: Option<i32>,
    pub font_size: f32,
    pub keep_screen_on: bool,
    pub wake_lock_held: bool,
    pub hud: bool,
    pub split_disabled: bool,
    pub pane_count: usize,
    pub focused_pane_id: u32,
    pub modal: ModalState,
}

/// Приёмник команд из интерактивных элементов интерфейса.
pub type CommandSink = Rc<dyn Fn(UiCommand, &mut Window, &mut App)>;

/// Ручка шторки `18x96dp` по вертикальному центру у левого края (`activity_termux.xml`).
pub fn render_drawer_handle(
    theme: &ThemePalette,
    safe_top: Pixels,
    safe_bottom: Pixels,
    safe_left: Pixels,
    on_cmd: CommandSink,
) -> impl IntoElement {
    let _p = crate::prof::scope("chrome.handle");
    let handle = div()
        .id("drawer-handle")
        .w(px(18.0))
        .h(px(96.0))
        .flex()
        .items_center()
        .occlude()
        .active(|s| s.opacity(0.75))
        .on_click(move |_: &ClickEvent, window, cx| {
            cx.stop_propagation();
            on_cmd(UiCommand::OpenDrawer, window, cx);
        })
        .justify_center()
        .rounded_r(px(12.))
        .bg(theme.handle)
        .border_1()
        .border_color(theme.handle_line)
        .child(icon_chevron_right(14., 1.6, theme.accent.opacity(0.65)));

    // Внешний контейнер без occlude/обработчиков не перехватывает клики по терминалу.
    div()
        .absolute()
        .left(safe_left)
        .top(safe_top)
        .bottom(safe_bottom)
        .flex()
        .items_center()
        .justify_center()
        .child(handle)
}

/// Язычок у правого края терминала: возвращает к окну программы.
pub fn render_window_handle(
    theme: &ThemePalette,
    safe_top: Pixels,
    safe_bottom: Pixels,
    safe_right: Pixels,
    on_cmd: CommandSink,
) -> impl IntoElement {
    let handle = div()
        .id("window-return")
        .w(px(26.0))
        .h(px(72.0))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .active(|s| s.opacity(0.75))
        .on_click(move |_: &ClickEvent, window, cx| {
            cx.stop_propagation();
            on_cmd(UiCommand::Window(crate::wayland::WindowCommand::Window), window, cx);
        })
        .rounded_l(px(12.))
        .bg(theme.surface2)
        .border_1()
        .border_color(theme.outline)
        .child(crate::icons::icon_control(crate::icons::Control::Window, 18., theme.accent));
    div()
        .absolute()
        .right(safe_right)
        .top(safe_top)
        .bottom(safe_bottom)
        .flex()
        .items_center()
        .justify_center()
        .child(handle)
}

/// Левая выдвижная шторка сеансов шириной `288dp` с затемнением фона.
pub fn render_drawer(
    props: &ChromeProps,
    theme: &ThemePalette,
    safe_top: Pixels,
    safe_bottom: Pixels,
    safe_left: Pixels,
    on_cmd: CommandSink,
) -> impl IntoElement {
    let _p = crate::prof::scope("chrome.drawer");
    if !props.drawer_open && props.drawer_drag_offset.is_none() {
        return empty_overlay();
    }

    let shift_x = drawer_shift_x(props.drawer_open, props.drawer_drag_offset);
    let openness = ((DRAWER_SPAN_DP + shift_x) / DRAWER_SPAN_DP).clamp(0.0, 1.0);

    let cmd_scrim = on_cmd.clone();
    let cmd_split = on_cmd.clone();
    let cmd_settings = on_cmd.clone();
    let cmd_kb = on_cmd.clone();
    let cmd_new = on_cmd.clone();
    let cmd_new_menu = on_cmd.clone();
    let full = terminals_full(props);
    let active_pane = props
        .sessions
        .iter()
        .find(|s| s.active)
        .and_then(|s| s.pane_badge);

    let header = div()
        .w_full()
        .pl(px(22.0))
        .pr(px(14.0))
        .pt(px(14.0))
        .pb(px(10.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0()
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .text_size(px(18.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.text)
                .child(tr("Сеансы", "Sessions"))
                .when_some(active_pane, |el, (index, color)| {
                    el.child(
                        div()
                            .text_size(px(12.))
                            .text_color(if theme.is_dark {
                                gpui::rgb(color).into()
                            } else {
                                theme.accent
                            })
                            .child(trf!("Активна панель {}", "Active pane {}", index + 1)),
                    )
                }),
        )
        .when(!props.split_disabled, |el| {
            el.child(
                div()
                    .id("drawer-split-btn")
                    .size(px(48.0))
                    .p(px(10.0))
                    .rounded_full()
                    .bg(theme.surface2)
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .occlude()
                    .active(|s| s.opacity(0.75))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        cmd_split(UiCommand::OpenSplitMenu, window, cx);
                    })
                    .child(icon_split(24.0, theme.text)),
            )
        })
        .child(
            div()
                .id("drawer-settings-btn")
                .size(px(48.0))
                .p(px(10.0))
                .rounded_full()
                .bg(theme.surface2)
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .occlude()
                .active(|s| s.opacity(0.75))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cmd_settings(UiCommand::OpenSettings, window, cx);
                })
                .child(icon_settings(24.0, theme.text)),
        );

    let sessions_list = div()
        .id("drawer-sessions-list")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .pb(px(8.0))
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .flex()
        .flex_col()
        .children(props.sessions.iter().map(|entry| render_session_row(entry, props.sessions.len() > 1, theme, on_cmd.clone())));

    let footer = div()
        .w_full()
        .pl(px(14.0))
        .pr(px(14.0))
        .pt(px(6.0))
        .pb(px(18.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .flex_shrink_0()
        .child(
            div()
                .id("drawer-keyboard-btn")
                .flex_1()
                .min_w(px(0.0))
                .h(px(56.0))
                .bg(theme.glass2)
                .rounded(px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.accent)
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .occlude()
                .active(|s| s.opacity(0.78))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cmd_kb(UiCommand::ToggleKeyboard, window, cx);
                })
                .child(tr("Клавиатура", "Keyboard")),
        )
        .child(
            div()
                .id("drawer-new-session-btn")
                .flex_1()
                .min_w(px(0.0))
                .h(px(56.0))
                .bg(if full { theme.surface2 } else { theme.accent })
                .rounded(px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .text_color(if full { theme.text2 } else { theme.on_accent })
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .occlude()
                .when(!full, |el| {
                    el.active(|s| s.opacity(0.78))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            cmd_new(UiCommand::NewSession, window, cx);
                        })
                })
                .child(if full {
                    tr("Лимит сеансов", "Session limit")
                } else {
                    tr("Новый сеанс", "New session")
                }),
        )
        .when(!full, |row| {
            row.child(
                div()
                    .id("drawer-new-session-menu")
                    .w(px(44.0))
                    .h(px(56.0))
                    .bg(theme.surface2)
                    .rounded(px(14.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.text)
                    .text_size(px(18.0))
                    .occlude()
                    .active(|s| s.opacity(0.78))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        cmd_new_menu(UiCommand::OpenNewSession, window, cx);
                    })
                    .child("…"),
            )
        });

    let panel = div()
        .id("drawer-panel")
        .size_full()
        .relative()
        .flex()
        .flex_col()
        .overflow_hidden()
        .occlude()
        .child(crate::fastcard::decor(
            theme.glass,
            theme.glass_line,
            28.0,
            1.0,
        ))
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(header)
        .child(sessions_list)
        .child(footer);

    div()
        .id("drawer-scrim")
        .absolute()
        .inset_0()
        .overflow_hidden()
        .bg(theme.scrim.opacity(openness))
        .occlude()
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            cmd_scrim(UiCommand::CloseDrawer, window, cx);
        })
        .child(
            div()
                .absolute()
                .top(safe_top)
                .bottom(safe_bottom)
                .left(px(shift_x) + safe_left * openness)
                .w(px(DRAWER_SPAN_DP))
                .p(px(DRAWER_MARGIN_DP))
                .child(panel),
        )
        .into_any_element()
}

/// Терминалов уже столько, сколько можно. Окна программ считаются отдельно.
fn terminals_full(props: &ChromeProps) -> bool {
    props.sessions.iter().filter(|s| !s.window).count() >= MAX_SESSIONS
}

fn drawer_shift_x(drawer_open: bool, drag_offset: Option<f32>) -> f32 {
    match drag_offset {
        Some(raw) if raw <= 0.0 => raw.clamp(-DRAWER_SPAN_DP, 0.0),
        Some(raw) if !drawer_open => {
            (raw.clamp(0.0, DRAWER_SPAN_DP) - DRAWER_SPAN_DP).clamp(-DRAWER_SPAN_DP, 0.0)
        }
        Some(_) | None => 0.0,
    }
}

fn render_session_row(
    entry: &SessionEntryView,
    can_close: bool,
    theme: &ThemePalette,
    on_cmd: CommandSink,
) -> impl IntoElement {
    let idx = entry.index;
    let session_id = entry.id;
    let exited_nonzero = !entry.running && matches!(entry.exit_code, Some(code) if code != 0);
    let title_color = if exited_nonzero {
        theme.danger
    } else {
        theme.text
    };
    let subtitle_color = if exited_nonzero {
        theme.danger
    } else {
        theme.text2
    };

    let primary_label = format!("{}  {}", idx + 1, entry.name);
    let status = if !entry.running {
        Some(trf!("Завершён ({})", "Finished ({})", entry.exit_code.unwrap_or(0)))
    } else {
        entry.pane_badge.map(|(pane, _)| trf!("Панель {}", "Pane {}", pane + 1))
    };
    let about = Some(entry.about.clone()).filter(|a| !a.is_empty());
    let secondary_label = status.into_iter().chain(about).collect::<Vec<_>>().join(" · ");

    let cmd_close = on_cmd.clone();
    let cmd_select = on_cmd.clone();
    let cmd_long = on_cmd.clone();
    let cmd_menu = on_cmd;

    let long_press_sensor = canvas(
        |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_bounds, hitbox, window, _cx| {
            let cmd_cb = cmd_long.clone();
            window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && event.phase == TouchPhase::Started
                    && !window.default_prevented()
                    && hitbox.is_hovered(window)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    cmd_cb(UiCommand::OpenSessionMenu(session_id), window, cx);
                }
            });
        },
    )
    .absolute()
    .inset_0();

    let text_col = div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(FontWeight::BOLD)
                .text_color(title_color)
                .truncate()
                .when(!entry.running, |el| el.line_through())
                .child(primary_label),
        )
        .when(!secondary_label.is_empty(), |el| {
            el.child(
                div()
                    .text_size(px(13.0))
                    .text_color(subtitle_color)
                    .truncate()
                    .when(!entry.running, |sub| sub.line_through())
                    .child(secondary_label),
            )
        });

    let menu_btn = div()
        .id(("session-menu-btn", entry.id))
        .w(px(40.0))
        .h(px(40.0))
        .rounded(px(10.0))
        .bg(theme.surface2.opacity(0.75))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .text_color(theme.text2)
        .text_size(px(15.0))
        .font_weight(FontWeight::BOLD)
        .occlude()
        .active(|s| s.opacity(0.65))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            cmd_menu(UiCommand::OpenSessionMenu(session_id), window, cx);
        })
        .gap(px(3.))
        .children((0..3).map(|_| div().size(px(3.)).rounded_full().bg(theme.text2)));
    let close_btn = div()
        .id(("session-close-btn", entry.id))
        .size(px(40.0))
        .rounded(px(10.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .occlude()
        .active(|s| s.opacity(0.65))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            cmd_close(UiCommand::AskClose(session_id), window, cx);
        })
        .child(icon_pane_close(15.0, theme.text2));
    #[cfg(test)]
    let close_btn = close_btn.relative().child(crate::macro_ui::spot(format!("session-close-{session_id}")));

    div()
        .id(("session-row", entry.id))
        .flex_shrink_0()
        .min_h(px(60.0))
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .mx(px(10.0))
        .my(px(1.0))
        .pl(px(22.0))
        .pr(px(4.0))
        .py(px(8.0))
        .rounded(px(16.0))
        .border_1()
        .border_color(if entry.active { theme.accent } else { gpui::transparent_black() })
        .when(entry.active, |el| el.bg(theme.accent_soft))
        .active(|s| s.opacity(0.78))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            cmd_select(UiCommand::SelectSession(session_id), window, cx);
        })
        .when_some(entry.pane_badge, |el, (_, color)| {
            el.child(
                div()
                    .absolute()
                    .left(px(10.0))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .child(div().size(px(8.0)).rounded_full().bg(gpui::rgb(color))),
            )
        })
        .child(long_press_sensor)
        .child(text_col)
        .child(menu_btn)
        .when(can_close, |el| el.child(close_btn))
}

/// Плавающая панель действий при активном выделении текста в терминале.
/// `lift` — насколько поднять полосу над верхом контейнера.
pub fn render_selection_bar(theme: &ThemePalette, lift: Pixels, on_cmd: CommandSink) -> impl IntoElement {
    let _p = crate::prof::scope("chrome.selbar");
    let copy_btn = action_chip(
        "sel-copy",
        tr("Копировать", "Copy"),
        theme.accent,
        theme.on_accent,
        UiCommand::CopySelection,
        on_cmd.clone(),
    );
    let paste_btn = action_chip(
        "sel-paste",
        tr("Вставить", "Paste"),
        theme.surface2,
        theme.text,
        UiCommand::PasteRequest,
        on_cmd.clone(),
    );
    let all_btn = action_chip(
        "sel-all",
        tr("Всё", "All"),
        theme.surface2,
        theme.text,
        UiCommand::SelectAll,
        on_cmd.clone(),
    );
    let url_btn = action_chip(
        "sel-url",
        tr("Ссылка", "Link"),
        theme.surface2,
        theme.text,
        UiCommand::OpenUrlPicker,
        on_cmd.clone(),
    );
    let menu_btn = action_chip(
        "sel-menu",
        tr("Меню", "Menu"),
        theme.surface2,
        theme.text,
        UiCommand::OpenContextMenu,
        on_cmd.clone(),
    );
    let close_btn = action_chip(
        "sel-close",
        "×",
        theme.surface2,
        theme.text2,
        UiCommand::ClearSelection,
        on_cmd,
    );

    let actions = [copy_btn.into_any_element(), paste_btn.into_any_element(), all_btn.into_any_element(), url_btn.into_any_element(), menu_btn.into_any_element()];
    floating_bar(theme, lift, actions, Some(close_btn.into_any_element()))
}

/// Меню правки над полем ввода, как у текстовых полей Android. `marked` — есть выделенное, `any` — есть текст.
pub fn render_edit_menu(theme: &ThemePalette, (marked, any): (bool, bool), command: fn(DraftCommand) -> UiCommand, on_cmd: CommandSink) -> impl IntoElement {
    let chip = |id, label, item| action_chip(id, label, theme.surface2, theme.text, command(DraftCommand::Menu(item)), on_cmd.clone()).into_any_element();
    let mut actions = vec![];
    if marked {
        actions.push(chip("draft-cut", tr("Вырезать", "Cut"), draft_field::CUT));
        actions.push(chip("draft-copy", tr("Копировать", "Copy"), draft_field::COPY));
    }
    actions.push(chip("draft-paste", tr("Вставить", "Paste"), draft_field::PASTE));
    if any {
        actions.push(chip("draft-all", tr("Всё", "All"), draft_field::SELECT_ALL));
    }
    floating_bar(theme, BAR_LIFT, actions, None)
}

/// Полоса действий высотой ~34dp поднята целиком над панелью, которой она принадлежит.
pub const BAR_LIFT: Pixels = px(40.0);

/// Место полосы для тестов.
fn bar_spot() -> Option<AnyElement> {
    #[cfg(test)]
    return Some(crate::macro_ui::spot("selection-bar".into()).into_any_element());
    #[cfg(not(test))]
    None
}

fn floating_bar(theme: &ThemePalette, lift: Pixels, actions: impl IntoIterator<Item = AnyElement>, close: Option<AnyElement>) -> impl IntoElement {
    let bar = div()
        .id("selection-bar")
        .max_w_full()
        .p(px(2.0))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.glass_line)
        .rounded(px(16.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .occlude()
        .on_click(|_, _, cx| cx.stop_propagation())
        .children(bar_spot())
        .child(
            div()
                .id("selection-actions")
                .min_w(px(0.))
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .flex()
                .gap(px(2.))
                .children(actions),
        )
        .children(close);

    div()
        .absolute()
        .top(-lift)
        .left_0()
        .right_0()
        .px(px(10.0))
        .flex()
        .justify_center()
        .child(bar)
}

/// Полоска на месте спрятанной панели: по ней панель возвращается.
pub fn render_show_strip(label: &'static str, command: UiCommand, theme: &ThemePalette, on_cmd: CommandSink) -> impl IntoElement {
    div()
        .id("show-strip")
        .w_full()
        .h(px(32.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.0))
        .bg(theme.surface2)
        .text_size(px(13.0))
        .text_color(theme.accent)
        .occlude()
        .active(|s| s.opacity(0.7))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_cmd(command.clone(), window, cx);
        })
        .child(label)
}

/// Высота панели клавиш, см. `render_toolbar`.
pub fn toolbar_height(props: &ChromeProps, low: bool) -> f32 {
    match (props.toolbar_visible, low) {
        (false, _) => 0.0,
        (true, true) => TOOLBAR_ROW_HEIGHT_DP,
        (true, false) => TOOLBAR_ROW_HEIGHT_DP * props.extra_keys.len().max(1) as f32 + if props.toolbar_nav_visible { 34.0 } else { 0.0 },
    }
}
pub const SHOW_STRIP: f32 = 32.0;

/// Нижний тулбар: полоса навигации `toolbar_nav` (`34dp`) и страницы (`Macros` / `ExtraKeys` / `TextInput`).
/// `low` — телефон боком: всё в одном ряду. Фон доходит до краёв экрана, `sides` — отступы слева и справа.
pub fn render_toolbar(
    props: &ChromeProps,
    theme: &ThemePalette,
    low: bool,
    sides: (Pixels, Pixels),
    on_cmd: CommandSink,
) -> impl IntoElement {
    let _p = crate::prof::scope("chrome.toolbar");
    if !props.toolbar_visible {
        return div().w_0().h_0().into_any_element();
    }

    let rows_count = if low { 1 } else { props.extra_keys.len().max(1) };
    let pager_height = TOOLBAR_ROW_HEIGHT_DP * (rows_count as f32);

    let page_view = match props.toolbar_page {
        ToolbarPage::Macros => render_macros_page(props, theme, pager_height, on_cmd.clone()),
        ToolbarPage::ExtraKeys => {
            render_extra_keys_page(props, theme, pager_height, low, on_cmd.clone())
        }
        ToolbarPage::TextInput => {
            let (text, sel) = (&props.text_input_buffer, props.text_input_sel);
            crate::draft_field::render(text, sel, props.text_input_focused, pager_height, theme, on_cmd.clone())
        }
    };

    div()
        .id("toolbar-root")
        .relative()
        .w_full()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .occlude()
        .on_click(|_, _, cx| cx.stop_propagation())
        .ml(-sides.0)
        .mr(-sides.1)
        .w_auto()
        .pl(sides.0)
        .pr(sides.1)
        .bg(if props.toolbar_nav_visible && !low { theme.bg } else { theme.toolbar_bg })
        .map(|el| match (props.toolbar_nav_visible, low) {
            (true, false) => el.child(render_toolbar_nav(props.toolbar_page, theme, None, props.glass_keys, on_cmd.clone())).child(page_view),
            (true, true) => el.child(render_toolbar_nav(props.toolbar_page, theme, Some(page_view), props.glass_keys, on_cmd.clone())),
            (false, _) => el.child(page_view),
        })
        .when(props.text_input_menu, |el| {
            let what = (props.text_input_sel.0 != props.text_input_sel.1, !props.text_input_buffer.is_empty());
            el.child(render_edit_menu(theme, what, UiCommand::Draft, on_cmd.clone()))
        })
        .when(props.has_selection && !props.text_input_menu, |el| {
            el.child(render_selection_bar(theme, BAR_LIFT, on_cmd))
        })
        .into_any_element()
}

/// Стрелки и «Меню». Боком между ними стоит сама страница `inside`, а не её название.
fn render_toolbar_nav(
    page: ToolbarPage,
    theme: &ThemePalette,
    inside: Option<AnyElement>,
    glass: bool,
    on_cmd: CommandSink,
) -> impl IntoElement {
    let (label_text, prev_page, next_page) = match page {
        ToolbarPage::Macros => (tr("●○○   Макросы", "●○○   Macros"), None, Some(ToolbarPage::ExtraKeys)),
        ToolbarPage::ExtraKeys => (
            tr("○●○   Клавиши", "○●○   Keys"),
            Some(ToolbarPage::Macros),
            Some(ToolbarPage::TextInput),
        ),
        ToolbarPage::TextInput => (tr("○○●  Ввод текста", "○○●  Text input"), Some(ToolbarPage::ExtraKeys), None),
    };

    let cmd_prev = on_cmd.clone();
    let cmd_next = on_cmd.clone();
    let cmd_glass = on_cmd.clone();
    let cmd_menu = on_cmd;

    let left_btn = div()
        .id("toolbar-nav-left")
        .w(px(48.0))
        .h_full()
        .mr(px(4.0))
        .p(px(5.0))
        .bg(theme.glass2)
        .rounded(px(12.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .when(prev_page.is_none(), |el| el.opacity(0.3))
        .when_some(prev_page, |el, target| {
            el.active(|s| s.opacity(0.75))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cmd_prev(UiCommand::SetToolbarPage(target), window, cx);
                })
        })
        .child(icon_chevron_left(20.0, 2.0, theme.text));

    let right_btn = div()
        .id("toolbar-nav-right")
        .w(px(48.0))
        .h_full()
        .ml(px(4.0))
        .p(px(5.0))
        .bg(theme.glass2)
        .rounded(px(12.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .when(next_page.is_none(), |el| el.opacity(0.3))
        .when_some(next_page, |el, target| {
            el.active(|s| s.opacity(0.75))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cmd_next(UiCommand::SetToolbarPage(target), window, cx);
                })
        })
        .child(icon_chevron_right(20.0, 2.0, theme.text));

    let low = inside.is_some();
    let center = inside.map_or_else(
        || {
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_center()
                .text_size(px(12.0))
                .text_color(theme.text2)
                .truncate()
                .child(label_text)
                .into_any_element()
        },
        |page| div().flex_1().min_w(px(0.0)).child(page).into_any_element(),
    );
    let center_strip = div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .child(center)
        .child(
            div()
                .id("toolbar-nav-glass")
                .size(px(24.0))
                .rounded(px(8.0))
                .bg(theme.surface2)
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .active(|s| s.opacity(0.72))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cmd_glass(UiCommand::ToggleGlassKeys, window, cx);
                })
                // Полукруг: закрашен целиком, пока панель непрозрачная.
                .child(
                    div()
                        .size(px(13.0))
                        .rounded_full()
                        .border_1()
                        .border_color(if glass { theme.accent } else { theme.text2 })
                        .child(div().h_full().w(gpui::relative(if glass { 0.5 } else { 1.0 })).rounded_l_full().when(!glass, |d| d.rounded_r_full()).bg(if glass { theme.accent } else { theme.text2 })),
                ),
        )
        .child(
            div()
                .id("toolbar-nav-menu")
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .bg(theme.surface2)
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .text_size(px(11.0))
                .text_color(theme.text2)
                .active(|s| s.opacity(0.72))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cmd_menu(UiCommand::OpenContextMenu, window, cx);
                })
                .child(tr("Меню", "Menu")),
        );

    div()
        .w_full()
        .h(px(if low { TOOLBAR_ROW_HEIGHT_DP } else { 34.0 }))
        .when(!low, |d| d.py(px(2.0)).bg(theme.bg).border_t_1().border_color(theme.outline))
        .px(px(4.0))
        .flex()
        .flex_row()
        .items_center()
        .child(left_btn)
        .child(center_strip)
        .child(right_btn)
}

fn render_extra_keys_page(
    props: &ChromeProps,
    theme: &ThemePalette,
    pager_height: f32,
    one_row: bool,
    on_cmd: CommandSink,
) -> AnyElement {
    div()
        .w_full()
        .h(px(pager_height))
        .p(px(2.0))
        .bg(theme.toolbar_bg)
        .flex()
        .when(!one_row, |d| d.flex_col())
        .gap(px(3.0))
        .children(props.extra_keys.iter().enumerate().map(|(row_idx, row)| {
            div()
                .when(!one_row, |d| d.w_full())
                .flex_1()
                .when(one_row, |d| d.h_full().min_w(px(0.0)).flex_grow(row.len() as f32))
                .min_h(px(0.0))
                .flex()
                .flex_row()
                .gap(px(3.0))
                .children(row.iter().enumerate().map(|(col_idx, key)| {
                    render_extra_key_button(row_idx, col_idx, key, theme, on_cmd.clone())
                }))
        }))
        .into_any_element()
}

/// Касания дополнительной клавиши: нажатие, а смахивание вверх даёт второе значение.
pub fn extra_key_touch(row: usize, col: usize, has_popup: bool, on_cmd: CommandSink) -> gpui::Stateful<gpui::Div> {
    let cmd_click = on_cmd.clone();
    div()
        .id(("extra-key", row * 1024 + col))
        .relative()
        .active(|s| s.opacity(0.72))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            cmd_click(
                UiCommand::PressExtraKey {
                    row,
                    col,
                    use_popup: false,
                },
                window,
                cx,
            );
        })
        .when(has_popup, |el| {
            let cmd_touch = on_cmd;
            let drag_sensor = canvas(
                |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |_bounds, hitbox, window, _cx| {
                    let cmd_cb = cmd_touch.clone();
                    window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        match event.phase {
                            TouchPhase::Started
                                if !window.default_prevented() && hitbox.is_hovered(window) =>
                            {
                                window.prevent_default();
                                cx.stop_propagation();
                            }
                            TouchPhase::Moved if hitbox.is_hovered(window) => {
                                cx.stop_propagation();
                            }
                            TouchPhase::Ended if hitbox.is_hovered(window) => {
                                cx.stop_propagation();
                                let dx = (event.position.x - event.start_position.x).as_f32();
                                let dy = (event.position.y - event.start_position.y).as_f32();
                                if dy <= -EXTRA_KEY_POPUP_DRAG_UP_DP {
                                    cmd_cb(
                                        UiCommand::PressExtraKey {
                                            row,
                                            col,
                                            use_popup: true,
                                        },
                                        window,
                                        cx,
                                    );
                                } else if dx.abs() < EXTRA_KEY_TAP_SLOP_DP
                                    && dy.abs() < EXTRA_KEY_TAP_SLOP_DP
                                {
                                    cmd_cb(
                                        UiCommand::PressExtraKey {
                                            row,
                                            col,
                                            use_popup: false,
                                        },
                                        window,
                                        cx,
                                    );
                                }
                            }
                            TouchPhase::Cancelled if hitbox.is_hovered(window) => {
                                cx.stop_propagation();
                            }
                            TouchPhase::Started
                            | TouchPhase::Moved
                            | TouchPhase::Ended
                            | TouchPhase::Cancelled => {}
                        }
                    });
                },
            )
            .absolute()
            .inset_0();
            el.child(drag_sensor)
        })
}

fn render_extra_key_button(
    row: usize,
    col: usize,
    key: &UiExtraKey,
    theme: &ThemePalette,
    on_cmd: CommandSink,
) -> impl IntoElement {
    let label_color = if key.active || key.locked {
        theme.accent
    } else {
        theme.text
    };
    let btn = extra_key_touch(row, col, key.popup_label.is_some(), on_cmd)
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .relative()
        .px(px(2.0))
        .bg(theme.surface2)
        .rounded(px(14.0))
        .when(key.active || key.locked, |el| {
            el.border_1().border_color(theme.accent.opacity(0.45))
        })
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::BOLD)
                .text_color(label_color)
                .whitespace_nowrap()
                .truncate()
                .child(key.label.clone()),
        )
        .when_some(key.popup_label.clone(), |el, popup| {
            el.child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .right(px(6.0))
                    .text_size(px(9.0))
                    .text_color(theme.text2)
                    .child(popup),
            )
        })
        .when(key.locked, |el| {
            el.child(
                div()
                    .absolute()
                    .bottom(px(2.0))
                    .w(px(20.0))
                    .h(px(2.0))
                    .rounded_full()
                    .bg(theme.accent),
            )
        });

    btn
}

fn render_macros_page(
    props: &ChromeProps,
    theme: &ThemePalette,
    pager_height: f32,
    on_cmd: CommandSink,
) -> AnyElement {
    let use_two_rows = pager_height >= 60.0;
    let running = props.macros.iter().any(|m| m.active);
    let side = |id: &'static str, icon, color, cmd: UiCommand| {
        let send = on_cmd.clone();
        div()
            .id(id)
            .w(px(46.0))
            .flex_1()
            .min_h(px(0.0))
            .rounded(px(14.0))
            .bg(theme.surface2)
            .flex()
            .items_center()
            .justify_center()
            .active(|s| s.opacity(0.72))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                send(cmd.clone(), window, cx);
            })
            .child(icon_control(icon, 18.0, color))
    };
    let controls = div()
        .h_full()
        .flex()
        .flex_shrink_0()
        .gap(px(3.0))
        .when(use_two_rows, |d| d.flex_col())
        .child(side("macro-add", Control::Plus, theme.accent, UiCommand::EditMacros(Edit::New)))
        .child(if running {
            side("macro-stop", Control::Stop, theme.danger, UiCommand::StopMacros)
        } else {
            side("macro-edit", Control::Edit, theme.text, UiCommand::EditMacros(Edit::List))
        });
    let strip =
        div()
            .id("toolbar-macros-scroll")
            .h_full()
            .flex_1()
            .min_w(px(0.0))
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .when_else(
                use_two_rows,
                |el| {
                    let col_count = props.macros.len().div_ceil(2);
                    el.children((0..col_count).map(|col_idx| {
                        let top_idx = col_idx * 2;
                        let bot_idx = top_idx + 1;
                        div()
                            .h_full()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(render_macro_pill(
                                top_idx,
                                &props.macros[top_idx],
                                theme,
                                true,
                                on_cmd.clone(),
                            ))
                            .when(bot_idx < props.macros.len(), |col_el| {
                                col_el.child(render_macro_pill(
                                    bot_idx,
                                    &props.macros[bot_idx],
                                    theme,
                                    true,
                                    on_cmd.clone(),
                                ))
                            })
                    }))
                },
                |el| {
                    el.children(props.macros.iter().enumerate().map(|(idx, item)| {
                        render_macro_pill(idx, item, theme, false, on_cmd.clone())
                    }))
                },
            );

    div()
        .w_full()
        .h(px(pager_height))
        .p(px(2.0))
        .bg(theme.toolbar_bg)
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(controls)
        .child(strip)
        .into_any_element()
}

/// Касания макроса: нажатие, удержание и правка по долгому нажатию.
pub fn macro_touch(index: usize, item: &UiMacroItem, on_cmd: CommandSink) -> gpui::Stateful<gpui::Div> {
    let hold = on_cmd.clone();
    let repeats = item.mode == Mode::Hold;
    let sensor = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, cx| {
            let owner = window.use_keyed_state(("macro-hold", index), cx, |_, _| ());
            let cmd = hold.clone();
            window.on_mouse_event(move |ev: &LongPressEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let trigger = match ev.phase {
                    TouchPhase::Started
                        if !window.default_prevented() && hitbox.is_hovered(window) =>
                    {
                        window.capture_long_press(&owner);
                        window.prevent_default();
                        if !repeats {
                            // Долгое нажатие открывает макрос для правки.
                            cx.stop_propagation();
                            crate::jni_bridge::haptic(1);
                            return cmd(UiCommand::EditMacros(Edit::Open(index)), window, cx);
                        }
                        Trigger::Hold
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled
                        if repeats && window.has_long_press_capture(&owner) =>
                    {
                        Trigger::Release
                    }
                    _ => return,
                };
                cx.stop_propagation();
                cmd(UiCommand::Macro(index, trigger), window, cx);
            });
        },
    )
    .absolute()
    .inset_0();
    div()
        .id(("macro-btn", index))
        .relative()
        .active(|s| s.opacity(0.72))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_cmd(UiCommand::Macro(index, Trigger::Tap), window, cx);
        })
        .child(sensor)
}
/// Значок макроса: что он сделает от нажатия.
pub fn macro_icon(item: &UiMacroItem) -> Option<Control> {
    match (item.active, item.mode) {
        (true, _) => Some(Control::Stop),
        (_, Mode::Loop) => Some(Control::Loop),
        (_, Mode::Hold) => Some(Control::Hold),
        _ => None,
    }
}

fn render_macro_pill(
    index: usize,
    item: &UiMacroItem,
    theme: &ThemePalette,
    half_height: bool,
    on_cmd: CommandSink,
) -> impl IntoElement {
    macro_touch(index, item, on_cmd)
        .flex_shrink_0()
        .min_w(px(64.0))
        .px(px(12.0))
        .when_else(
            half_height,
            |el| el.flex_1().min_h(px(0.0)),
            |el| el.h_full(),
        )
        .bg(if item.active {
            theme.accent
        } else {
            theme.surface2
        })
        .rounded(px(14.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .text_size(px(14.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if item.active {
            theme.on_accent
        } else {
            theme.text
        })
        .whitespace_nowrap()
        .children(macro_icon(item).map(|icon| icon_control(icon, 14.0, if item.active { theme.on_accent } else { theme.accent })))
        .child(div().max_w(px(190.0)).truncate().child(item.name.clone()))
}

/// Модальные диалоги и контекстные меню интерфейса.
pub fn render_modal(
    props: &ChromeProps,
    theme: &ThemePalette,
    on_cmd: CommandSink,
) -> impl IntoElement {
    let _p = crate::prof::scope("chrome.modal");
    match &props.modal {
        ModalState::None => empty_overlay(),
        ModalState::ContextMenu => render_context_menu_modal(props, theme, on_cmd),
        ModalState::SessionMenu(id) => render_session_menu_modal(*id, props, theme, on_cmd),
        ModalState::ConfirmClose(id) => render_confirm_close_modal(*id, props, theme, on_cmd),
        ModalState::SelectUrlList { urls } => render_url_list_modal(urls, theme, on_cmd),
        ModalState::SelectUrlAction { url } => render_url_action_modal(url, theme, on_cmd),
        ModalState::ConfirmPaste { text } => render_confirm_paste_modal(text, theme, on_cmd),
        ModalState::RenameSession { buffer, .. } => render_rename_session_modal(buffer, theme, on_cmd),
        ModalState::NewSession => render_new_session_modal(theme, on_cmd),
        ModalState::StyleDialog => render_style_modal(props, theme, on_cmd),
        ModalState::HelpDialog => render_help_modal(theme, on_cmd),
        ModalState::Update(news) => render_update_modal(news, theme, on_cmd),
        ModalState::SplitMenu => render_split_menu_modal(props, theme, on_cmd),
        ModalState::WindowMenu(menu) => render_window_menu(menu, theme, on_cmd),
        ModalState::ChooseSplit {
            pane_id,
            orientation,
        } => render_split_chooser(*pane_id, *orientation, props, theme, on_cmd),
    }
}

fn render_new_session_modal(theme: &ThemePalette, on_cmd: CommandSink) -> AnyElement {
    use crate::pty::SessionKind::*;
    let item = |id: &'static str, label: &'static str, kind, named| {
        let cmd = Some(UiCommand::StartSession { kind, named });
        modal_menu_item(id, label, None, theme.text, false, theme, cmd, on_cmd.clone())
    };
    let list = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(item("new-named", tr("С именем…", "Named…"), Default, true))
        .when(crate::paths::paths().standalone(), |d| d.child(item("new-arch", "Arch Linux", Arch, false)))
        .child(item("new-termux", "Termux", Termux, false))
        .child(item("new-failsafe", tr("Аварийный (оболочка Android)", "Failsafe (Android shell)"), Failsafe, false));
    modal_shell("new-session-modal", tr("Новый сеанс", "New session"), 300.0, theme, on_cmd.clone(), list, Vec::new())
}

fn render_split_chooser(
    pane_id: u32,
    orientation: SplitOrientation,
    props: &ChromeProps,
    theme: &ThemePalette,
    on_cmd: CommandSink,
) -> AnyElement {
    let side = match orientation {
        SplitOrientation::Horizontal => tr("Справа от", "Right of"),
        SplitOrientation::Vertical => tr("Под сеансом", "Below session"),
    };
    let title = props
        .sessions
        .iter()
        .find(|s| s.pane_id == Some(pane_id))
        .map(|s| format!("{side} №{}  {}", s.index + 1, s.name))
        .unwrap_or_else(|| side.to_string());
    let list = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .children(
            props
                .sessions
                .iter()
                .filter(|s| s.pane_id.is_none())
                .map(|s| {
                    let title = if s.about.is_empty() { s.name.clone() } else { format!("{} · {}", s.name, s.about) };
                    modal_menu_item(
                        ("pick-session", s.id),
                        format!("{}  {}", s.index + 1, title),
                        (!s.running).then_some(tr("Завершён", "Finished")),
                        theme.text,
                        false,
                        theme,
                        Some(UiCommand::PlaceSession {
                            pane_id,
                            orientation,
                            session: Some(s.id),
                        }),
                        on_cmd.clone(),
                    )
                }),
        )
        .when(!terminals_full(props), |el| {
            el.child(modal_menu_item(
                "split-new",
                tr("+ Новый сеанс", "+ New session"),
                None,
                theme.accent,
                false,
                theme,
                Some(UiCommand::PlaceSession {
                    pane_id,
                    orientation,
                    session: None,
                }),
                on_cmd.clone(),
            ))
        });
    modal_shell(
        "split-chooser",
        title,
        320.,
        theme,
        on_cmd.clone(),
        list,
        vec![modal_button(
            "split-cancel",
            tr("Отмена", "Cancel"),
            theme.surface2,
            theme.text,
            UiCommand::CancelModal,
            on_cmd,
        )],
    )
}

fn render_window_menu(menu: &crate::wayland::Menu, theme: &ThemePalette, on_cmd: CommandSink) -> AnyElement {
    use crate::wayland::WindowCommand;
    let settings = menu.settings;
    let on = |on: bool| Some(if on { tr("вкл", "on") } else { tr("выкл", "off") });
    let item = |id: &'static str, label: &str, badge, enabled: bool, command| {
        let color = if enabled { theme.text } else { theme.text2 };
        let command = enabled.then_some(UiCommand::Window(command));
        modal_menu_item(id, label.to_string(), badge, color, !enabled, theme, command, on_cmd.clone())
    };
    let list = div()
        .id("window-menu-list")
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(item("window-terminal", tr("К терминалу", "To the terminal"), None, true, WindowCommand::Terminal))
        .child(item("window-next", tr("Следующее окно", "Next window"), None, menu.windows > 1, WindowCommand::Next))
        .child(item("window-full", tr("Полный экран", "Full screen"), on(menu.fullscreen), true, WindowCommand::Fullscreen))
        .children(menu.glass.map(|glass| item("window-glass", tr("Прозрачная клавиатура", "See-through keyboard"), on(glass), true, WindowCommand::Glass)))
        .child(item("window-scale", tr("Масштаб", "Scale"), None, true, WindowCommand::ScaleBar))
        .child(item("window-mode", tr("Мышь с курсором", "Mouse with a cursor"), on(settings.touchpad), true, WindowCommand::Touchpad))
        .when(settings.touchpad, |el| {
            el.child(item("window-buttons", tr("Кнопки мыши", "Mouse buttons"), on(settings.buttons), true, WindowCommand::Buttons))
        })
        .child(modal_menu_item(
            "window-close",
            if menu.closing { tr("Завершить принудительно", "Force quit") } else { tr("Закрыть окно", "Close window") },
            None,
            theme.danger,
            false,
            theme,
            Some(UiCommand::Window(WindowCommand::Close)),
            on_cmd.clone(),
        ));
    let cancel = modal_button("window-menu-cancel", tr("Готово", "Done"), theme.surface2, theme.text, UiCommand::CancelModal, on_cmd.clone());
    modal_shell("modal-window-menu", menu.title.clone(), 320.0, theme, on_cmd, list, vec![cancel])
}

fn render_split_menu_modal(
    props: &ChromeProps,
    theme: &ThemePalette,
    on_cmd: CommandSink,
) -> AnyElement {
    let can_split = props.pane_count < MAX_PANES && !props.split_disabled;
    let choose = props.sessions.len() > props.pane_count;
    let can_close = props.pane_count > 1;
    let list = div()
        .id("split-menu-list")
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(modal_menu_item(
            "split-right",
            if choose {
                tr("Добавить справа", "Add on the right")
            } else {
                tr("Новый сеанс справа", "New session on the right")
            },
            None,
            if can_split { theme.text } else { theme.text2 },
            !can_split,
            theme,
            can_split.then_some(UiCommand::SplitPane {
                pane_id: props.focused_pane_id,
                orientation: SplitOrientation::Horizontal,
            }),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "split-down",
            if choose {
                tr("Добавить снизу", "Add below")
            } else {
                tr("Новый сеанс снизу", "New session below")
            },
            None,
            if can_split { theme.text } else { theme.text2 },
            !can_split,
            theme,
            can_split.then_some(UiCommand::SplitPane {
                pane_id: props.focused_pane_id,
                orientation: SplitOrientation::Vertical,
            }),
            on_cmd.clone(),
        ))
        .when(can_close, |el| {
            el.when_some(props.sessions.iter().find(|s| s.active), |el, active| {
                el.child(modal_menu_item(
                    "split-only",
                    tr("На весь экран", "Fill the screen"),
                    None,
                    theme.text,
                    false,
                    theme,
                    Some(UiCommand::ShowOnly(active.id)),
                    on_cmd.clone(),
                ))
            })
            .child(modal_menu_item(
                "split-swap",
                tr("Обменять с соседней панелью", "Swap with the next pane"),
                None,
                theme.text,
                false,
                theme,
                Some(UiCommand::SwapFocusedPane),
                on_cmd.clone(),
            ))
            .child(modal_menu_item(
                "split-close",
                tr("Скрыть панель", "Hide pane"),
                None,
                theme.danger,
                false,
                theme,
                Some(UiCommand::ClosePane(props.focused_pane_id)),
                on_cmd.clone(),
            ))
        });

    modal_shell(
        "split-menu-modal",
        tr("Разделение экрана", "Split screen"),
        300.0,
        theme,
        on_cmd,
        list,
        Vec::new(),
    )
}

fn render_context_menu_modal(
    props: &ChromeProps,
    theme: &ThemePalette,
    on_cmd: CommandSink,
) -> AnyElement {
    let kill_label = match props.current_pid {
        Some(pid) => format!("Kill process ({pid})"),
        None => "Kill process".to_owned(),
    };

    let list = div()
        .id("context-menu-list")
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(modal_menu_item(
            "ctx-url",
            "Select URL",
            None,
            theme.text,
            false,
            theme,
            Some(UiCommand::OpenUrlPicker),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "ctx-share-transcript",
            "Share transcript",
            None,
            theme.text,
            false,
            theme,
            Some(UiCommand::ShareTranscript),
            on_cmd.clone(),
        ))
        .when(props.has_selection, |el| {
            el.child(modal_menu_item(
                "ctx-share-sel",
                "Share selected text",
                None,
                theme.text,
                false,
                theme,
                Some(UiCommand::ShareSelection),
                on_cmd.clone(),
            ))
        })
        .child(modal_menu_item(
            "ctx-reset",
            "Reset",
            None,
            theme.text,
            false,
            theme,
            Some(UiCommand::ResetTerminal),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "ctx-kill",
            kill_label,
            None,
            if props.current_pid.is_some() {
                theme.danger
            } else {
                theme.text2.opacity(0.45)
            },
            props.current_pid.is_none(),
            theme,
            props.current_pid.map(|_| UiCommand::KillCurrentProcess),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "ctx-style",
            "Style",
            None,
            theme.text,
            false,
            theme,
            Some(UiCommand::OpenStyle),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "ctx-keep-screen",
            "Keep screen on",
            props.keep_screen_on.then_some("●"),
            theme.text,
            false,
            theme,
            Some(UiCommand::ToggleKeepScreenOn),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "ctx-wake-lock",
            "Wake lock",
            props.wake_lock_held.then_some("●"),
            theme.text,
            false,
            theme,
            Some(UiCommand::ToggleWakeLock),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "ctx-toolbar-nav",
            "Toolbar nav",
            props.toolbar_nav_visible.then_some("●"),
            theme.text,
            false,
            theme,
            Some(UiCommand::ToggleToolbarNav),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "ctx-help",
            "Help",
            None,
            theme.text,
            false,
            theme,
            Some(UiCommand::OpenHelp),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "ctx-settings",
            "Settings",
            None,
            theme.text,
            false,
            theme,
            Some(UiCommand::OpenSettings),
            on_cmd.clone(),
        ));

    modal_shell(
        "modal-context-menu",
        tr("Меню терминала", "Terminal menu"),
        340.0,
        theme,
        on_cmd.clone(),
        list,
        vec![modal_button(
            "ctx-close",
            tr("Закрыть", "Close"),
            theme.surface2,
            theme.text,
            UiCommand::CancelModal,
            on_cmd,
        )],
    )
}

fn render_session_menu_modal(
    session_id: u64,
    props: &ChromeProps,
    theme: &ThemePalette,
    on_cmd: CommandSink,
) -> AnyElement {
    let Some(entry) = props.sessions.iter().find(|s| s.id == session_id) else {
        return empty_overlay();
    };
    let title = format!("{}  {}", entry.index + 1, entry.name);
    let hidden = !entry.active && entry.pane_id.is_none();
    let can_split = hidden && props.pane_count < MAX_PANES && !props.split_disabled;
    let body = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .when(can_split, |el| {
            el.child(modal_menu_item(
                "session-right",
                tr("Открыть справа", "Open on the right"),
                Some("→"),
                theme.text,
                false,
                theme,
                Some(UiCommand::PlaceSession {
                    pane_id: props.focused_pane_id,
                    orientation: SplitOrientation::Horizontal,
                    session: Some(entry.id),
                }),
                on_cmd.clone(),
            ))
            .child(modal_menu_item(
                "session-below",
                tr("Открыть снизу", "Open below"),
                Some("↓"),
                theme.text,
                false,
                theme,
                Some(UiCommand::PlaceSession {
                    pane_id: props.focused_pane_id,
                    orientation: SplitOrientation::Vertical,
                    session: Some(entry.id),
                }),
                on_cmd.clone(),
            ))
        })
        .when(!entry.active && entry.pane_id.is_some(), |el| {
            el.child(modal_menu_item(
                "session-swap",
                tr("Поменять с активной панелью", "Swap with the active pane"),
                None,
                theme.text,
                false,
                theme,
                Some(UiCommand::SwapWithActive(entry.id)),
                on_cmd.clone(),
            ))
        })
        .when_some(
            entry.pane_id.filter(|_| props.pane_count > 1),
            |el, pane_id| {
                el.child(modal_menu_item(
                    "session-only",
                    tr("На весь экран", "Fill the screen"),
                    None,
                    theme.text,
                    false,
                    theme,
                    Some(UiCommand::ShowOnly(entry.id)),
                    on_cmd.clone(),
                ))
                .child(modal_menu_item(
                    "session-hide",
                    tr("Скрыть панель", "Hide pane"),
                    None,
                    theme.text,
                    false,
                    theme,
                    Some(UiCommand::ClosePane(pane_id)),
                    on_cmd.clone(),
                ))
            },
        )
        .child(modal_menu_item(
            "session-rename",
            tr("Переименовать", "Rename"),
            None,
            theme.text,
            false,
            theme,
            Some(UiCommand::StartRenameSession(session_id)),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "session-close",
            if entry.running {
                tr("Завершить сеанс", "End session")
            } else {
                tr("Закрыть сеанс", "Close session")
            },
            None,
            theme.danger,
            false,
            theme,
            Some(UiCommand::AskClose(session_id)),
            on_cmd.clone(),
        ));

    modal_shell(
        "modal-session-menu",
        title,
        320.0,
        theme,
        on_cmd.clone(),
        body,
        vec![modal_button(
            "session-menu-cancel",
            tr("Отмена", "Cancel"),
            theme.surface2,
            theme.text,
            UiCommand::CancelModal,
            on_cmd,
        )],
    )
}

/// Вопрос перед закрытием сеанса, в котором идёт программа.
fn render_confirm_close_modal(session_id: u64, props: &ChromeProps, theme: &ThemePalette, on_cmd: CommandSink) -> AnyElement {
    let Some(entry) = props.sessions.iter().find(|s| s.id == session_id) else {
        return empty_overlay();
    };
    let running = Some(entry.about.as_str()).filter(|a| !a.is_empty()).unwrap_or(&entry.name);
    let body = div().text_size(px(14.0)).text_color(theme.text2).child(trf!(
        "Сейчас работает: {}. Если закрыть сеанс, программа остановится.", "Running now: {}. Closing the session stops it.", running
    ));
    let button = |id, label, bg, fg, cmd| modal_button(id, label, bg, fg, cmd, on_cmd.clone());
    let mut buttons = vec![button("close-cancel", tr("Отмена", "Cancel"), theme.surface2, theme.text, UiCommand::CancelModal)];
    if let Some(pane) = entry.pane_id.filter(|_| props.pane_count > 1) {
        buttons.push(button("close-hide", tr("В фон", "Hide"), theme.surface2, theme.text, UiCommand::ClosePane(pane)));
    }
    buttons.push(button("close-now", tr("Закрыть", "Close"), theme.danger, theme.on_accent, UiCommand::CloseSession(session_id)));
    modal_shell("modal-confirm-close", format!("{}  {}", entry.index + 1, entry.name), 320.0, theme, on_cmd.clone(), body, buttons)
}

/// Та же страница обновления, но листом снизу.
fn render_update_modal(news: &crate::update::News, theme: &ThemePalette, on_cmd: CommandSink) -> AnyElement {
    use crate::news_view::Act;
    let build = news.build;
    let act = Rc::new(move |act: Act, window: &mut Window, cx: &mut App| match act {
        Act::Update | Act::Load => on_cmd(UiCommand::Update, window, cx),
        Act::Skip => on_cmd(UiCommand::SkipUpdate(build), window, cx),
        _ => on_cmd(UiCommand::CancelModal, window, cx),
    });
    crate::news_view::render(Some(news), theme.is_dark, true, act)
}

fn render_url_list_modal(urls: &[String], theme: &ThemePalette, on_cmd: CommandSink) -> AnyElement {
    let body = if urls.is_empty() {
        div()
            .py(px(12.0))
            .text_size(px(14.0))
            .text_color(theme.text2)
            .child(tr("Ссылок на экране и в истории нет", "There are no links on the screen or in the history"))
    } else {
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .children(urls.iter().enumerate().map(|(idx, url)| {
                let cmd_cb = on_cmd.clone();
                let picked = url.clone();
                div()
                    .id(("url-list-item", idx))
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .bg(theme.surface2)
                    .rounded(px(12.0))
                    .text_size(px(13.0))
                    .text_color(theme.accent)
                    .truncate()
                    .active(|s| s.opacity(0.75))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        cmd_cb(UiCommand::PickUrl(picked.clone()), window, cx);
                    })
                    .child(url.clone())
            }))
    };

    modal_shell(
        "modal-url-list",
        tr("Ссылки в терминале", "Links in the terminal"),
        420.0,
        theme,
        on_cmd.clone(),
        body,
        vec![modal_button(
            "url-list-close",
            tr("Закрыть", "Close"),
            theme.surface2,
            theme.text,
            UiCommand::CancelModal,
            on_cmd,
        )],
    )
}

fn render_url_action_modal(url: &str, theme: &ThemePalette, on_cmd: CommandSink) -> AnyElement {
    let url_box = div()
        .w_full()
        .p(px(10.0))
        .bg(theme.surface2)
        .rounded(px(12.0))
        .text_size(px(12.0))
        .text_color(theme.accent)
        .truncate()
        .child(url.to_owned());

    let body = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(url_box)
        .child(modal_menu_item(
            "url-act-copy",
            tr("Копировать", "Copy"),
            None,
            theme.text,
            false,
            theme,
            Some(UiCommand::UrlCopy(url.to_owned())),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "url-act-open",
            tr("Открыть", "Open"),
            None,
            theme.text,
            false,
            theme,
            Some(UiCommand::UrlOpen(url.to_owned())),
            on_cmd.clone(),
        ))
        .child(modal_menu_item(
            "url-act-share",
            tr("Поделиться", "Share"),
            None,
            theme.text,
            false,
            theme,
            Some(UiCommand::UrlShare(url.to_owned())),
            on_cmd.clone(),
        ));

    modal_shell(
        "modal-url-action",
        tr("Действие со ссылкой", "Link action"),
        380.0,
        theme,
        on_cmd.clone(),
        body,
        vec![modal_button(
            "url-act-cancel",
            tr("Отмена", "Cancel"),
            theme.surface2,
            theme.text,
            UiCommand::CancelModal,
            on_cmd,
        )],
    )
}

fn render_confirm_paste_modal(text: &str, theme: &ThemePalette, on_cmd: CommandSink) -> AnyElement {
    let preview: String = text.chars().take(600).collect();
    let truncated_hint = (text.chars().count() > 600).then_some("…");

    let body = div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(13.0))
                .text_color(theme.text2)
                .child(tr("Текст содержит переносы строк или управляющие символы, которые могут сразу выполнить команды в терминале.", "The text has line breaks or control characters that can run commands in the terminal at once.")),
        )
        .child(
            div()
                .id("confirm-paste-preview")
                .w_full()
                .max_h(px(130.0))
                .p(px(10.0))
                .bg(theme.surface2)
                .border_1()
                .border_color(theme.outline)
                .rounded(px(12.0))
                .overflow_y_scroll()
                .text_size(px(12.0))
                .text_color(theme.text)
                .child(match truncated_hint {
                    Some(suffix) => format!("{preview}{suffix}"),
                    None => preview,
                }),
        );

    modal_shell(
        "modal-confirm-paste",
        tr("Подтвердить вставку", "Confirm paste"),
        420.0,
        theme,
        on_cmd.clone(),
        body,
        vec![
            modal_button(
                "paste-cancel",
                tr("Отмена", "Cancel"),
                theme.surface2,
                theme.text,
                UiCommand::CancelModal,
                on_cmd.clone(),
            ),
            modal_button(
                "paste-confirm",
                tr("Вставить", "Paste"),
                theme.accent,
                theme.on_accent,
                UiCommand::ConfirmPaste(text.to_owned()),
                on_cmd,
            ),
        ],
    )
}

fn render_rename_session_modal(
    buffer: &str,
    theme: &ThemePalette,
    on_cmd: CommandSink,
) -> AnyElement {
    let has_text = !buffer.is_empty();
    let display = if has_text {
        buffer.to_owned()
    } else {
        tr("Нажмите, чтобы ввести имя сеанса...", "Tap to enter a session name...").to_owned()
    };

    let cmd_kb = on_cmd.clone();
    let cmd_bs = on_cmd.clone();
    let cmd_clr = on_cmd.clone();

    let body = div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .id("rename-session-input")
                .w_full()
                .min_h(px(42.0))
                .px(px(12.0))
                .py(px(8.0))
                .bg(theme.surface2)
                .border_1()
                .border_color(theme.accent.opacity(0.65))
                .rounded(px(12.0))
                .flex()
                .items_center()
                .active(|s| s.opacity(0.8))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cmd_kb(UiCommand::ToggleKeyboard, window, cx);
                })
                .child(
                    div()
                        .w_full()
                        .text_size(px(14.0))
                        .text_color(if has_text {
                            theme.text
                        } else {
                            theme.text2.opacity(0.75)
                        })
                        .truncate()
                        .child(display),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .justify_end()
                .gap(px(6.0))
                .child(action_chip(
                    "rename-bs",
                    icon_backspace(theme.text),
                    theme.surface2,
                    theme.text,
                    UiCommand::BackspaceTextInput,
                    cmd_bs,
                ))
                .child(action_chip(
                    "rename-clear",
                    tr("Очистить", "Clear"),
                    theme.surface2,
                    theme.text2,
                    UiCommand::ClearTextInput,
                    cmd_clr,
                )),
        );

    modal_shell(
        "modal-rename-session",
        tr("Переименовать сеанс", "Rename session"),
        380.0,
        theme,
        on_cmd.clone(),
        body,
        vec![
            modal_button(
                "rename-cancel",
                tr("Отмена", "Cancel"),
                theme.surface2,
                theme.text,
                UiCommand::CancelModal,
                on_cmd.clone(),
            ),
            modal_button(
                "rename-save",
                tr("Сохранить", "Save"),
                theme.accent,
                theme.on_accent,
                UiCommand::ConfirmRenameSession,
                on_cmd,
            ),
        ],
    )
}

fn render_style_modal(
    props: &ChromeProps,
    theme: &ThemePalette,
    on_cmd: CommandSink,
) -> AnyElement {
    let font_row = div()
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .bg(theme.surface2)
        .rounded(px(12.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(14.0))
                .text_color(theme.text)
                .child(tr("Размер шрифта", "Font size")),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(action_chip(
                    "style-font-dec",
                    "−",
                    theme.surface,
                    theme.text,
                    UiCommand::ChangeFontSize(-1.0),
                    on_cmd.clone(),
                ))
                .child(
                    div()
                        .min_w(px(48.0))
                        .text_center()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.accent)
                        .child(format!("{:.0} pt", props.font_size)),
                )
                .child(action_chip(
                    "style-font-inc",
                    "+",
                    theme.surface,
                    theme.text,
                    UiCommand::ChangeFontSize(1.0),
                    on_cmd.clone(),
                )),
        );

    let theme_row = modal_menu_item(
        "style-theme-toggle",
        tr("Тема оформления", "Theme"),
        Some(if props.dark_theme {
            tr("Тёмная", "Dark")
        } else {
            tr("Светлая", "Light")
        }),
        theme.text,
        false,
        theme,
        Some(UiCommand::ToggleDarkTheme),
        on_cmd.clone(),
    );

    let reload_btn = modal_menu_item(
        "style-reload-cfg",
        tr("Перечитать termux.properties / colors.properties", "Reload termux.properties / colors.properties"),
        None,
        theme.accent,
        false,
        theme,
        Some(UiCommand::ReloadConfig),
        on_cmd.clone(),
    );

    let body = div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(font_row)
        .child(theme_row)
        .child(reload_btn);

    modal_shell(
        "modal-style",
        tr("Оформление (Style)", "Appearance (Style)"),
        400.0,
        theme,
        on_cmd.clone(),
        body,
        vec![modal_button(
            "style-close",
            tr("Закрыть", "Close"),
            theme.surface2,
            theme.text,
            UiCommand::CancelModal,
            on_cmd,
        )],
    )
}

fn render_help_modal(theme: &ThemePalette, on_cmd: CommandSink) -> AnyElement {
    let lines = [
        (
            tr("Тап по терминалу", "Tap the terminal"),
            tr("Открывает ссылку под пальцем или вызывает клавиатуру.", "Opens the link under your finger or shows the keyboard."),
        ),
        (
            tr("Долгое нажатие", "Long press"),
            tr("Включает выделение текста и панель копирования.", "Starts text selection and shows the copy panel."),
        ),
        (
            tr("Колесо макросов", "Macro wheel"),
            tr("Дважды коснитесь терминала и удерживайте третье касание. Ведите к макросу и отпустите. В центре — отмена.", "Tap the terminal twice and hold the third touch. Move to a macro and release. The centre cancels."),
        ),
        (
            tr("Щипок двумя пальцами", "Two-finger pinch"),
            tr("Плавно меняет размер шрифта терминала.", "Smoothly changes the terminal font size."),
        ),
        (tr("Прокрутка свайпом", "Swipe to scroll"), tr("Листает историю терминала с инерцией.", "Scrolls the terminal history with inertia.")),
        (
            tr("Ручка слева (18×96dp)", "Handle on the left (18×96dp)"),
            tr("Открывает шторку сеансов и настроек.", "Opens the drawer with sessions and settings."),
        ),
        (
            tr("Долгое нажатие на сеанс", "Long press on a session"),
            tr("Меню переименования и закрытия сеанса.", "Menu for renaming and closing the session."),
        ),
        (
            tr("Свайп вверх по extra-key", "Swipe up on an extra key"),
            tr("Вводит альтернативный popup-символ (например «|» на «-»).", "Types the alternative popup character (for example “|” on “-”)."),
        ),
        (
            "Toolbar nav",
            tr("Переключает страницы тулбара: Макросы / Клавиши / Ввод текста.", "Switches toolbar pages: Macros / Keys / Text input."),
        ),
    ];

    let body = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .children(lines.into_iter().map(|(head, desc)| {
            div()
                .w_full()
                .p(px(10.0))
                .bg(theme.surface2)
                .rounded(px(12.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text)
                        .child(head),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.text2)
                        .child(desc),
                )
        }));

    modal_shell(
        "modal-help",
        tr("Справка god-termux", "god-termux help"),
        420.0,
        theme,
        on_cmd.clone(),
        body,
        vec![modal_button(
            "help-close",
            tr("Понятно", "Got it"),
            theme.accent,
            theme.on_accent,
            UiCommand::CancelModal,
            on_cmd,
        )],
    )
}

fn modal_shell(
    id: &'static str,
    title: impl Into<SharedString>,
    max_width: f32,
    theme: &ThemePalette,
    on_cmd: CommandSink,
    body: impl IntoElement,
    footer_buttons: Vec<AnyElement>,
) -> AnyElement {
    let header = div()
        .w_full()
        .px(px(16.0))
        .pt(px(14.0))
        .pb(px(10.0))
        .border_b_1()
        .border_color(theme.outline)
        .flex_shrink_0()
        .text_size(px(16.0))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.text)
        .truncate()
        .child(title.into());

    let scroll_body = div()
        .id((id, 1usize))
        .w_full()
        .flex_initial()
        .min_h(px(0.0))
        .px(px(14.0))
        .py(px(12.0))
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .child(body);

    let footer = div()
        .w_full()
        .px(px(14.0))
        .pt(px(8.0))
        .pb(px(12.0))
        .border_t_1()
        .border_color(theme.outline)
        .flex_shrink_0()
        .flex()
        .flex_row()
        .justify_end()
        .gap(px(8.0))
        .children(footer_buttons);

    let card = div()
        .id((id, 2usize))
        .w_full()
        .max_w(px(max_width))
        .max_h_full()
        .relative()
        .overflow_hidden()
        .flex()
        .flex_col()
        .occlude()
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(crate::fastcard::decor(
            theme.glass,
            theme.glass_line,
            22.0,
            1.0,
        ))
        .child(header)
        .child(scroll_body)
        .child(footer);

    div()
        .id("modal-backdrop")
        .absolute()
        .inset_0()
        .p(px(16.0))
        .bg(theme.scrim)
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_cmd(UiCommand::CancelModal, window, cx);
        })
        .child(card)
        .into_any_element()
}

fn modal_menu_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    right_badge: Option<&'static str>,
    text_color: Hsla,
    disabled: bool,
    theme: &ThemePalette,
    cmd: Option<UiCommand>,
    on_cmd: CommandSink,
) -> impl IntoElement {
    div()
        .id(id)
        .w_full()
        .min_h(px(40.0))
        .px(px(12.0))
        .py(px(8.0))
        .bg(theme.surface2)
        .rounded(px(12.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .when(!disabled, |el| el.active(|s| s.opacity(0.75)))
        .when_some(cmd.filter(|_| !disabled), |el, command| {
            el.on_click(move |_, window, cx| {
                cx.stop_propagation();
                on_cmd(command.clone(), window, cx);
            })
        })
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(text_color)
                .truncate()
                .child(label.into()),
        )
        .when_some(right_badge, |el, badge| {
            el.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.accent)
                    .child(badge),
            )
        })
}

fn modal_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    bg: Hsla,
    fg: Hsla,
    cmd: UiCommand,
    on_cmd: CommandSink,
) -> AnyElement {
    let id: ElementId = id.into();
    #[cfg(test)]
    let spot = crate::macro_ui::spot(id.to_string());
    let button = div()
        .id(id)
        .h(px(38.0))
        .px(px(16.0))
        .bg(bg)
        .rounded(px(12.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.0))
        .font_weight(FontWeight::BOLD)
        .text_color(fg)
        .active(|s| s.opacity(0.76))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_cmd(cmd.clone(), window, cx);
        })
        .child(label.into());
    #[cfg(test)]
    let button = button.relative().child(spot);
    button.into_any_element()
}

fn action_chip(
    id: impl Into<ElementId>,
    label: impl IntoElement,
    bg: Hsla,
    fg: Hsla,
    cmd: UiCommand,
    on_cmd: CommandSink,
) -> impl IntoElement {
    let compact = matches!(
        cmd,
        UiCommand::CopySelection
            | UiCommand::PasteRequest
            | UiCommand::SelectAll
            | UiCommand::OpenUrlPicker
            | UiCommand::OpenContextMenu
            | UiCommand::ClearSelection
            | UiCommand::Draft(_)
    );
    div()
        .id(id)
        .h(px(if compact { 28. } else { 32. }))
        .px(px(if compact { 7. } else { 10. }))
        .bg(bg)
        .rounded(px(12.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .whitespace_nowrap()
        .active(|s| s.opacity(0.75))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_cmd(cmd.clone(), window, cx);
        })
        .child(label)
}

fn empty_overlay() -> AnyElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .w_0()
        .h_0()
        .into_any_element()
}

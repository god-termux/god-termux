//! Настройки управления окнами и команды боковой панели.
use super::{send, set_scale, Command, Panel};
use crate::{jni_bridge, lock, renderer::CanvasAction, ui_chrome::{ModalState, ToolbarPage}, Root};
use gpui::Context;
use serde::{Deserialize, Serialize};

pub const MIN_SCALE: f32 = 0.75;
pub const MAX_SCALE: f32 = 4.0;
const SCALE_STEP: f32 = 0.25;

/// Как управлять окнами. Сохраняется вместе с видом приложения.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Весь экран — тачпад с курсором. Иначе палец касается самого окна.
    pub touchpad: bool,
    /// ЛКМ, СКМ и ПКМ под окном в режиме тачпада.
    pub buttons: bool,
    /// Увеличенный кусочек окна над пальцем или курсором.
    pub lens: bool,
    /// Пикселей экрана в точке окна, 0 — по плотности экрана.
    pub scale: f32,
    /// Прозрачная клавиатура поверх окна. Пока не выбрано — как в терминале.
    pub glass: Option<bool>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { touchpad: false, buttons: true, lens: false, scale: 0.0, glass: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowCommand {
    Menu,
    Keyboard,
    /// Панель клавиш приложения: ESC, CTRL, стрелки.
    Keys,
    /// Кнопки макросов для окон.
    Macros,
    Touchpad,
    Lens,
    Buttons,
    /// Второй ряд кнопок.
    More,
    /// Прячет кнопки в полоску внизу и возвращает их.
    Bar,
    Fullscreen,
    /// Прозрачная клавиатура поверх окна или обычная под ним.
    Glass,
    /// Кнопки масштаба под окном.
    ScaleBar,
    /// Крупнее или мельче на один шаг.
    Scale(i8),
    ResetScale,
    /// Из терминала к последнему окну.
    Window,
    /// Следующая вкладка с окном.
    Next,
    Terminal,
    Close,
}

/// Что показывает меню окна.
#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub title: String,
    pub settings: Settings,
    pub fullscreen: bool,
    /// Прозрачна ли своя клавиатура. `None`, когда она выключена.
    pub glass: Option<bool>,
    pub windows: usize,
    /// Программу уже просили закрыться.
    pub closing: bool,
}

impl Root {
    fn window_menu(&self) -> ModalState {
        let c = lock(&self.core);
        let Some(session) = c.sessions.active() else { return ModalState::None };
        let Some(pane) = &session.window else { return ModalState::None };
        ModalState::WindowMenu(Menu {
            title: session.display_name().to_string(),
            settings: c.ui.windows,
            fullscreen: c.fullscreen,
            glass: self.own_keyboard.then(|| c.ui.windows.glass.unwrap_or(self.glass_keys)),
            windows: c.window_sessions().len(),
            closing: pane.closing,
        })
    }

    /// Сообщает программе и Android, что окно заняло весь экран или уступило его.
    pub(crate) fn sync_windows(&mut self) -> bool {
        let (focus, fullscreen) = {
            let c = lock(&self.core);
            let focus = c.active_window();
            if focus.is_some() {
                self.last_window = c.sessions.active().map(|s| s.id);
            }
            (focus, focus.filter(|_| c.fullscreen))
        };
        if focus != self.window_focus {
            // У окна и терминала разные наборы кнопок.
            if focus.is_some() != self.window_focus.is_some() {
                lock(&self.core).player.stop();
                std::mem::swap(&mut self.page, &mut self.other_page);
            }
            self.window_focus = focus;
            send(Command::Focus(focus));
        }
        let was = std::mem::replace(&mut self.window_full, fullscreen);
        if was != fullscreen {
            for (id, on) in [(was, false), (fullscreen, true)] {
                if let Some(id) = id {
                    send(Command::Fullscreen(id, on));
                }
            }
            if was.is_some() != fullscreen.is_some() {
                self.sync_bars();
            }
        }
        fullscreen.is_some()
    }

    /// Открывает панель над кнопками окна, а открытую убирает.
    fn toggle_panel(&mut self, panel: Panel) {
        self.window_panel = if self.window_panel == panel { Panel::None } else { panel };
    }

    fn toggle_page(&mut self, page: ToolbarPage) {
        if std::mem::replace(&mut self.page, page) != page {
            self.window_panel = Panel::None;
        }
        self.toggle_panel(Panel::Keys);
    }

    pub(crate) fn window_command(&mut self, command: WindowCommand, cx: &mut Context<Self>) {
        let settings = |root: &Self, change: &dyn Fn(&mut Settings)| change(&mut lock(&root.core).ui.windows);
        self.modal = ModalState::None;
        match command {
            WindowCommand::Menu => self.modal = self.window_menu(),
            // Размер клавиатуры известен точно, даже если её закрыли жестом.
            WindowCommand::Keyboard if jni_bridge::insets_px().2 > 0 || crate::softkeys::shown() => self.set_keyboard(false),
            WindowCommand::Keyboard => self.canvas_action(CanvasAction::ShowIme, cx),
            WindowCommand::Keys => self.toggle_page(ToolbarPage::ExtraKeys),
            WindowCommand::Macros => self.toggle_page(ToolbarPage::Macros),
            WindowCommand::More => self.toggle_panel(Panel::More),
            WindowCommand::Lens => {
                self.window_panel = Panel::None;
                settings(self, &|s: &mut Settings| s.lens = !s.lens);
            }
            WindowCommand::Touchpad => settings(self, &|s: &mut Settings| s.touchpad = !s.touchpad),
            WindowCommand::Buttons => settings(self, &|s: &mut Settings| s.buttons = !s.buttons),
            WindowCommand::Bar => {
                self.window_panel = Panel::None;
                self.bar_hidden = !self.bar_hidden;
            }
            WindowCommand::Scale(step) => {
                let scale = (super::scale() + f32::from(step) * SCALE_STEP).clamp(MIN_SCALE, MAX_SCALE);
                lock(&self.core).ui.windows.scale = scale;
                set_scale(scale);
            }
            WindowCommand::ResetScale => {
                lock(&self.core).ui.windows.scale = 0.0;
                set_scale(0.0);
            }
            WindowCommand::ScaleBar => self.toggle_panel(Panel::Scale),
            WindowCommand::Fullscreen => {
                self.window_panel = Panel::None;
                let mut c = lock(&self.core);
                c.fullscreen = !c.fullscreen;
            }
            WindowCommand::Glass => {
                let glass = self.glass_keys;
                settings(self, &|s: &mut Settings| s.glass = Some(!s.glass.unwrap_or(glass)));
            }
            WindowCommand::Next | WindowCommand::Terminal | WindowCommand::Window => {
                let mut c = lock(&self.core);
                let target = match command {
                    WindowCommand::Terminal => c.last_terminal(),
                    WindowCommand::Window => self.last_window.filter(|&id| c.sessions.by_id(id).is_some()),
                    _ => None,
                };
                let target = target.or_else(|| c.next_window());
                if let Some(session) = target {
                    if let Some(panes) = c.panes.as_mut() {
                        panes.select_session(session);
                    }
                    c.sessions.switch_to_id(session);
                }
            }
            WindowCommand::Close => {
                let mut c = lock(&self.core);
                let id = c.sessions.active().filter(|s| s.window.is_some()).map(|s| s.id);
                if let Some(id) = id {
                    c.close_session(id);
                }
            }
        }
        cx.notify();
    }
}

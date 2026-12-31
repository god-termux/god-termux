//! Окна программ Linux во вкладках. `server` говорит с программами,
//! `view` показывает картинку и передаёт касания, здесь они связаны с сеансами.
mod controls;
mod hand;
mod keys;
mod server;
mod view;

pub use controls::{Menu, Settings, WindowCommand};
pub use keys::{decode, Key, Mods, Press, Stroke};
pub use server::{Button, Command, WindowId};
pub use view::{render, window_bar, Open, Panel};

use crate::{i18n::tr, lock, paths::paths, split::PaneManager, Core, Shared};
use gpui::RenderImage;
use gpui_wgpu::external::{self, ExternalFrame};
use image::{Frame, RgbaImage};
use server::{Event, Layer};
use smithay::reexports::calloop::channel::Sender;
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex, OnceLock,
    },
};

struct Server {
    commands: Sender<Command>,
    /// Пикселей экрана в точке интерфейса.
    density: f32,
    /// Пикселей экрана в точке композитора, биты `f32`.
    scale: AtomicU32,
}

static SERVER: OnceLock<Option<Server>> = OnceLock::new();
/// Картинки, которые больше не видны: их память на GPU освобождает главный поток.
static UNUSED: Mutex<Vec<Arc<RenderImage>>> = Mutex::new(Vec::new());

/// Картинка для GPUI. Убирает себя с GPU, когда становится не нужна.
pub struct Picture {
    image: Arc<RenderImage>,
    /// Ширина и высота в пикселях. У кадра в видеопамяти `image` — пустышка с нужным номером.
    size: (u32, u32),
}

impl Picture {
    fn from_bgra(w: u32, h: u32, data: Vec<u8>) -> Option<Self> {
        // GPUI ждёт BGRA, хотя тип называется RGBA.
        let frame = Frame::new(RgbaImage::from_raw(w, h, data)?);
        Some(Self { image: Arc::new(RenderImage::new(vec![frame])), size: (w, h) })
    }

    fn from_gpu(frame: ExternalFrame) -> Option<Self> {
        if !external::ready() {
            return None;
        }
        let (.., w, h) = frame.crop;
        let mut picture = Self::from_bgra(1, 1, vec![0; 4])?;
        picture.size = (w, h);
        external::show(picture.image.id, frame);
        Some(picture)
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        external::forget(self.image.id);
        UNUSED.lock().unwrap_or_else(|e| e.into_inner()).push(self.image.clone());
    }
}

/// Освобождает память GPU от старых кадров.
pub fn free_unused(window: &mut gpui::Window) {
    for image in std::mem::take(&mut *UNUSED.lock().unwrap_or_else(|e| e.into_inner())) {
        let _ = window.drop_image(image);
    }
}

/// Окно программы внутри сеанса.
#[derive(Clone)]
pub struct Pane {
    pub id: WindowId,
    size: (f32, f32),
    layers: Vec<Layer>,
    /// Размер, который уже отправлен программе.
    area: Arc<Mutex<(i32, i32)>>,
    hand: Arc<Mutex<hand::Hand>>,
    pub settings: Settings,
    /// Программу уже просили закрыться.
    pub closing: bool,
    /// Вкладка, поверх которой открылось окно. После закрытия она вернётся на место.
    from: Option<u64>,
}

fn runtime_dir() -> PathBuf {
    PathBuf::from(paths().prefix()).join("var/run/god-wayland")
}

/// Переменные, по которым программы находят композитор.
pub fn env() -> Vec<(String, String)> {
    let dir = runtime_dir();
    [
        ("XDG_RUNTIME_DIR", dir.display().to_string()),
        ("WAYLAND_DISPLAY", dir.join("wayland-0").display().to_string()),
        ("XDG_SESSION_TYPE", "wayland".into()),
        // Кадры идут через обычную память, OpenGL для окон пока нет.
        ("GSK_RENDERER", "cairo".into()),
    ]
    .map(|(k, v)| (k.into(), v))
    .into()
}

pub fn send(command: Command) {
    #[cfg(test)]
    let Some(command) = probe::catch(command) else { return };
    if let Some(Some(server)) = SERVER.get() {
        let _ = server.commands.send(command);
    }
}

/// Запускает композитор один раз. `density` — пикселей экрана в точке интерфейса.
pub fn start(core: &Shared, density: f32) {
    SERVER.get_or_init(|| {
        let scale = match lock(core).ui.windows.scale {
            scale if scale > 0.0 => scale.clamp(controls::MIN_SCALE, controls::MAX_SCALE),
            _ => auto_scale(density),
        };
        let weak = Arc::downgrade(core);
        let start = || -> io::Result<_> {
            let dir = runtime_dir();
            fs::create_dir_all(&dir)?;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
            server::start(&dir.join("wayland-0"), scale.into(), move |event| {
                if let Some(core) = weak.upgrade() {
                    lock(&core).wayland_event(event);
                }
            })
        };
        match start() {
            Ok(commands) => Some(Server { commands, density, scale: AtomicU32::new(scale.to_bits()) }),
            Err(e) => {
                log::error!("Wayland: {e}");
                None
            }
        }
    });
}

/// При целом масштабе картинка чёткая у всех программ, при дробном — только у тех,
/// кто его понимает. 0,7 — потому что окна Linux рассчитаны на экран шире телефона.
fn auto_scale(density: f32) -> f32 {
    (density * 0.7).round().max(1.0)
}

/// Масштаб в процентах от обычного.
fn percent() -> f32 {
    SERVER.get().and_then(Option::as_ref).map_or(100.0, |s| scale() / auto_scale(s.density) * 100.0)
}

fn scale() -> f32 {
    SERVER.get().and_then(Option::as_ref).map_or(1.0, |s| f32::from_bits(s.scale.load(Ordering::Relaxed)))
}

/// Точек интерфейса в одной точке композитора.
fn unit() -> f32 {
    SERVER.get().and_then(Option::as_ref).map_or(1.0, |s| scale() / s.density)
}

/// `scale` 0 — вернуть обычный.
fn set_scale(scale: f32) {
    if let Some(Some(server)) = SERVER.get() {
        let scale = if scale > 0.0 { scale } else { auto_scale(server.density) };
        server.scale.store(scale.to_bits(), Ordering::Relaxed);
        send(Command::Scale(scale.into()));
    }
}

impl Core {
    fn window_index(&self, id: WindowId) -> Option<usize> {
        self.sessions
            .session_ids()
            .iter()
            .position(|&sid| self.sessions.by_id(sid).and_then(|s| s.window.as_ref()).is_some_and(|w| w.id == id))
    }

    fn wayland_event(&mut self, event: Event) {
        match event {
            Event::Opened(id) => self.open_window(id),
            Event::Title(id, title) => {
                if let Some(s) = self.window_index(id).and_then(|i| self.sessions.get_mut(i)) {
                    s.shell_name = title;
                }
            }
            Event::Frame(id, size, layers) => {
                let pane = self.window_index(id).and_then(|i| self.sessions.get_mut(i)).and_then(|s| s.window.as_mut());
                if let Some(pane) = pane {
                    (pane.size, pane.layers) = (size, layers);
                }
            }
            Event::Fullscreen(id, on) => {
                if self.active_window() == Some(id) {
                    self.fullscreen = on;
                }
            }
            Event::Closed(id) => {
                self.fullscreen &= self.active_window() != Some(id);
                if let Some(index) = self.window_index(id) {
                    let session = self.sessions.get(index).map(|s| s.id);
                    let from = session.and_then(|id| self.opener(id));
                    if let (Some(id), Some(from), Some(panes)) = (session, from, self.panes.as_mut()) {
                        match (panes.pane_for_session(id), panes.pane_for_session(from)) {
                            (Some(pane), None) => panes.assign(pane, from),
                            _ => false,
                        };
                    }
                    self.sessions.close_at(index);
                    self.after_close(session);
                    if let Some(id) = self.panes.as_ref().and_then(PaneManager::focused_session_id) {
                        self.sessions.switch_to_id(id);
                    }
                }
            }
        }
        self.repaint();
    }

    /// Вкладка, поверх которой открылось окно, если её ещё не закрыли.
    fn opener(&self, session: u64) -> Option<u64> {
        let from = self.sessions.by_id(session)?.window.as_ref()?.from?;
        self.sessions.by_id(from).map(|s| s.id)
    }

    fn open_window(&mut self, id: WindowId) {
        let from = self.sessions.active().map(|s| s.id);
        let window = Pane {
            id,
            size: (0.0, 0.0),
            layers: Vec::new(),
            area: Default::default(),
            hand: Arc::new(Mutex::new(hand::Hand::new(id))),
            settings: self.ui.windows,
            closing: false,
            from,
        };
        let Some(session) = self.sessions.add_window(window) else {
            log::warn!("Wayland: слишком много окон");
            return send(Command::Close(id));
        };
        if let Some(s) = self.sessions.by_id_mut(session) {
            s.shell_name = tr("Окно", "Window").into();
        }
        match self.panes.as_mut() {
            Some(panes) => {
                let focused = panes.focused_id();
                panes.assign(focused, session);
            }
            None => self.panes = Some(PaneManager::new(session)),
        }
        self.notify_service();
    }

    /// Окно, которому сейчас идёт ввод.
    pub fn active_window(&self) -> Option<WindowId> {
        self.sessions.active()?.window.as_ref().map(|w| w.id)
    }

    /// Клавиша настоящей клавиатуры для открытого окна. `false` — ею займётся терминал.
    pub fn window_key(&mut self, key: &crate::keys::Key) -> bool {
        let scan = key.scan;
        let press = Press { scan, ch: key.typed(), down: key.action == crate::keys::DOWN, caps: key.caps, num: key.num };
        if !press.down {
            let Some(i) = self.window_keys.iter().position(|k| k.0 == scan) else { return false };
            let (_, id) = self.window_keys.remove(i);
            send(Command::Press(id, press));
            return true;
        }
        if self.window_keys.iter().any(|k| k.0 == scan) {
            return true;
        }
        let busy = self.route != crate::Route::Terminal || self.pages.kind.is_some();
        let (arrow, insert) = (matches!(key.code, 19..=22), key.code == 124);
        // Shift+Insert вставляет, Ctrl+Alt+стрелки переходят между панелями.
        let ours = insert && key.shift || arrow && key.ctrl && key.alt && self.panes.as_ref().is_some_and(|p| p.is_multi());
        let Some(id) = self.active_window().filter(|_| keys::for_window(scan) && !busy && !ours) else { return false };
        self.window_keys.push((scan, id));
        send(Command::Press(id, press));
        true
    }

    /// Приложение уходит с экрана, об отпускании клавиш оно может и не узнать.
    pub fn release_window_keys(&mut self) {
        if !std::mem::take(&mut self.window_keys).is_empty() {
            send(Command::ReleaseKeys);
        }
    }

    fn window_sessions(&self) -> Vec<u64> {
        let window = |id: &u64| self.sessions.by_id(*id).is_some_and(|s| s.window.is_some());
        self.sessions.session_ids().iter().copied().filter(window).collect()
    }

    /// Есть ли окно, которого сейчас нет на экране. Из терминала к нему ведёт язычок справа.
    pub fn hidden_window(&self) -> bool {
        self.active_window().is_none()
            && self.window_sessions().iter().any(|&id| {
                self.panes.as_ref().is_none_or(|p| p.pane_for_session(id).is_none())
            })
    }

    /// Следующая вкладка с окном, по кругу.
    fn next_window(&self) -> Option<u64> {
        let (ids, active) = (self.window_sessions(), self.sessions.active()?.id);
        let next = ids.iter().position(|&id| id == active).map_or(0, |i| i + 1);
        ids.get(next).or(ids.first()).copied()
    }

    /// Терминал, поверх которого открылось окно, иначе ближайший перед ним.
    pub fn last_terminal(&self) -> Option<u64> {
        let mut from = self.sessions.active()?.id;
        while let Some(id) = self.opener(from) {
            from = id;
        }
        if self.sessions.by_id(from).is_some_and(|s| s.window.is_none()) {
            return Some(from);
        }
        let terminal = |&i: &usize| self.sessions.get(i).is_some_and(|s| s.window.is_none());
        let active = self.sessions.active_index();
        let index = (0..active).rev().chain(active + 1..self.sessions.len()).find(terminal)?;
        self.sessions.get(index).map(|s| s.id)
    }

    /// Закрывает сеанс. Окну сначала даётся время спросить о сохранении,
    /// повторное закрытие обрывает связь с программой.
    pub fn close_session(&mut self, id: u64) {
        let Some(session) = self.sessions.by_id_mut(id) else { return };
        if let Some(window) = &mut session.window {
            send(if window.closing { Command::Kill(window.id) } else { Command::Close(window.id) });
            window.closing = true;
            return;
        }
        if let Some(index) = self.sessions.index_of(id) {
            self.sessions.close_at(index);
            self.after_close(Some(id));
        }
    }
}

/// Окно без композитора для тестов клавиатуры: команды остаются в этом потоке.
#[cfg(test)]
pub(crate) mod probe {
    use super::*;
    use std::cell::RefCell;
    thread_local!(static SENT: RefCell<Option<Vec<Command>>> = const { RefCell::new(None) });

    pub(super) fn catch(command: Command) -> Option<Command> {
        SENT.with_borrow_mut(|s| match s {
            Some(list) => {
                list.push(command);
                None
            }
            None => Some(command),
        })
    }
    /// Что ушло окну с прошлого раза. Первый вызов начинает запись.
    pub(crate) fn sent() -> Vec<Command> {
        SENT.with_borrow_mut(|s| s.replace(vec![]).unwrap_or_default())
    }
    /// Открывает окно со строками на светлом фоне.
    pub(crate) fn open(core: &mut Core, id: WindowId, w: u32, h: u32) {
        core.wayland_event(Event::Opened(id));
        // Строки разной длины вместо текста: сквозь них видно, что над окном прозрачное.
        let ink = |x: u32, y: u32| y % 24 < 9 && x > 16 && x < w * (5 + y / 24 % 4) / 9 && x % 41 > 6;
        let data = (0..w * h).flat_map(|i| if ink(i % w, i / w) { [0x50, 0x40, 0x30, 0xff] } else { [0xfa, 0xf8, 0xf6, 0xff] }).collect();
        let picture = Arc::new(Picture::from_bgra(w, h, data).unwrap());
        let layer = Layer { x: 0., y: 0., w: w as f32, h: h as f32, picture };
        core.wayland_event(Event::Frame(id, (w as f32, h as f32), vec![layer]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{platform_wrap::TerminalPlatform, session::SessionManager, split::SplitRect, split_test::test_core, ui_chrome::{ModalState, ToolbarPage}, Root};
    use gpui::{PinchEvent, point, px, AppContext as _, Application, NoopTextSystem, PlatformInput, TouchEvent, TouchId, TouchPhase};
    use server::Touch;
    use smithay::backend::input::AxisSource;
    use smithay::reexports::calloop::channel;

    /// Окно от открытия до закрытия: вкладка, картинка, касания, клавиши.
    #[test]
    fn window_lives_in_a_tab() {
        let (commands, sent) = channel::channel();
        assert!(SERVER.set(Some(Server { commands, density: 2.0, scale: AtomicU32::new(1f32.to_bits()) })).is_ok());
        let next = move || std::iter::from_fn(|| sent.try_recv().ok()).collect::<Vec<_>>();

        let mut sessions = SessionManager::new();
        let shell = sessions.add_session(24, 80, 100).unwrap();
        let bounds = Arc::new(Mutex::new(SplitRect::new(0., 0., 0., 0.)));
        let core = test_core(sessions, PaneManager::new(shell), bounds);
        lock(&core).wayland_event(Event::Opened(7));
        lock(&core).wayland_event(Event::Title(7, "Блокнот".into()));
        {
            let c = lock(&core);
            assert_eq!((c.sessions.len(), c.active_window()), (2, Some(7)));
            assert_eq!(c.sessions.active().unwrap().display_name(), "Блокнот");
        }
        let picture = Arc::new(Picture::from_bgra(2, 2, vec![255; 16]).unwrap());
        let layer = Layer { x: 0., y: 0., w: 100., h: 100., picture };

        let platform = gpui::bench_platform(None, Arc::new(NoopTextSystem));
        Application::with_platform(TerminalPlatform::wrap(platform)).run(move |cx| {
            let model = core.clone();
            let window = cx.open_window(Default::default(), move |_, cx| cx.new(|_| Root::new(model))).unwrap();
            let window: gpui::AnyWindowHandle = window.into();
            window
                .update(cx, |root, w, cx| {
                    let root = root.downcast::<Root>().unwrap();
                    w.draw(cx).clear(cx);
                    let first = next();
                    let Some(&Command::Resize(7, aw, ah)) = first.iter().find(|c| matches!(c, Command::Resize(..))) else {
                        panic!("{first:?}")
                    };
                    assert!(matches!(first[0], Command::Focus(Some(7))) && aw > 200 && ah > 200, "{first:?}");
                    assert!(first.iter().any(|c| matches!(c, Command::Shown(7))));

                    lock(&core).wayland_event(Event::Frame(7, (aw as f32, ah as f32), vec![layer]));
                    w.draw(cx).clear(cx);
                    assert!(!next().iter().any(|c| matches!(c, Command::Resize(..))), "размер не менялся");

                    // Настоящая мышь: наведение, правая кнопка с движением, колесо.
                    let at = |x: f32| point(px(x), px(200.));
                    let (button, modifiers) = (gpui::MouseButton::Right, Default::default());
                    for event in [
                        PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at(150.), pressed_button: None, modifiers }),
                        PlatformInput::MouseDown(gpui::MouseDownEvent { button, position: at(150.), modifiers, click_count: 1, first_mouse: false }),
                        PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at(160.), pressed_button: Some(button), modifiers }),
                        PlatformInput::MouseUp(gpui::MouseUpEvent { button, position: at(160.), modifiers, click_count: 1 }),
                        PlatformInput::Scroll(gpui::ScrollEvent { position: at(150.), delta: gpui::ScrollDelta::Lines(point(0., 3.)), ..Default::default() }),
                    ] {
                        w.dispatch_event(event, cx);
                        w.draw(cx).clear(cx);
                    }
                    let mouse: String = next()
                        .iter()
                        .filter_map(|c| match c {
                            Command::Point(7, ..) => Some('p'),
                            Command::Button(7, Button::Right, down) => Some(if *down { 'd' } else { 'u' }),
                            Command::Scroll(7, _, _, _, dy, AxisSource::Wheel) if *dy == -15.0 => Some('w'),
                            Command::Shown(_) => None,
                            other => panic!("{other:?}"),
                        })
                        .collect();
                    assert_eq!(mouse, "ppdppuw");

                    // Клавиатура: и нажатие, и отпускание; повторы программа делает сама.
                    let key = |scan, action, code, shift| crate::keys::Key { scan, action, code, shift, ..Default::default() };
                    let mut c = lock(&core);
                    assert!(c.window_key(&key(29, 0, 113, false)) && c.window_key(&key(29, 0, 113, false)));
                    assert!(!c.window_key(&key(114, 0, 25, false)), "громкость");
                    assert!(!c.window_key(&key(110, 0, 124, true)), "Shift+Insert вставляет");
                    assert!(c.window_key(&key(29, 1, 113, false)) && !c.window_key(&key(29, 1, 113, false)));
                    assert!(c.window_key(&key(17, 0, 51, false)));
                    c.release_window_keys();
                    drop(c);
                    let press = |scan, down| Command::Press(7, Press { scan, down, ..Default::default() });
                    assert_eq!(next(), [press(29, true), press(29, false), press(17, true), Command::ReleaseKeys]);

                    // Касание с движением доходит целиком, хотя между событиями окно перерисовано.
                    for (phase, y) in [(TouchPhase::Started, 200.), (TouchPhase::Moved, 230.), (TouchPhase::Ended, 230.)] {
                        let event = TouchEvent { id: TouchId(1), phase, position: point(px(150.), px(y)), ..Default::default() };
                        w.dispatch_event(PlatformInput::Touch(event), cx);
                        w.draw(cx).clear(cx);
                    }
                    let touches: Vec<_> = next()
                        .into_iter()
                        .filter_map(|c| match c {
                            Command::Touch(7, phase, x, y) => Some((phase, x, y)),
                            _ => None,
                        })
                        .collect();
                    let phases: Vec<_> = touches.iter().map(|t| t.0).collect();
                    assert_eq!(phases, [Touch::Down, Touch::Move, Touch::Up]);
                    // 30 точек интерфейса — это 60 точек окна при масштабе 0,5.
                    assert!((touches[1].2 - touches[0].2 - 60.0).abs() < 0.01, "{touches:?}");

                    // Два пальца прокручивают, тачпад показывает курсор и кнопки мыши.
                    for (phase, y) in [(TouchPhase::Started, 300.), (TouchPhase::Moved, 280.), (TouchPhase::Ended, 280.)] {
                        let position = point(px(150.), px(y));
                        w.dispatch_event(PlatformInput::Pinch(PinchEvent { position, phase, ..Default::default() }), cx);
                        w.draw(cx).clear(cx);
                    }
                    let scroll = next();
                    assert!(scroll.iter().any(|c| matches!(c, Command::Scroll(7, _, _, _, dy, _) if (dy - 40.0).abs() < 0.01)));
                    assert!(scroll.contains(&Command::ScrollEnd(7)), "{scroll:?}");
                    let run = |command, w: &mut gpui::Window, cx: &mut gpui::App| {
                        root.update(cx, |root, cx| root.window_command(command, cx));
                        w.draw(cx).clear(cx);
                        (next(), root.read(cx).modal.clone())
                    };
                    let (sent, _) = run(WindowCommand::Touchpad, w, cx);
                    // Кнопки мыши заняли место под окном.
                    let smaller = sent.iter().any(|c| matches!(c, Command::Resize(7, x, y) if *x == aw && *y < ah));
                    assert!(smaller && lock(&core).ui.windows.touchpad, "{sent:?}");
                    let (_, menu) = run(WindowCommand::Menu, w, cx);
                    let ModalState::WindowMenu(menu) = menu else { panic!("нет меню") };
                    assert_eq!((menu.title.as_str(), menu.windows, menu.closing), ("Блокнот", 1, false));
                    // Вдвое крупнее — вдвое меньше точек.
                    run(WindowCommand::ScaleBar, w, cx);
                    (0..3).for_each(|_| drop(run(WindowCommand::Scale(1), w, cx)));
                    let (sent, modal) = run(WindowCommand::Scale(1), w, cx);
                    assert!(sent.contains(&Command::Scale(2.0)) && matches!(modal, ModalState::None), "окно видно: {sent:?}");
                    assert!(sent.iter().any(|c| matches!(c, Command::Resize(7, x, _) if (x * 2 - aw).abs() <= 1)), "{sent:?}");
                    let (sent, _) = run(WindowCommand::ResetScale, w, cx);
                    assert!(sent.contains(&Command::Scale(1.0)));
                    run(WindowCommand::ScaleBar, w, cx);
                    run(WindowCommand::Touchpad, w, cx);
                    // Полный экран: окну достаются поля и системные панели, кнопки остаются. В терминале он не действует.
                    let (sent, _) = run(WindowCommand::Fullscreen, w, cx);
                    let bigger = |c: &Command| matches!(c, Command::Resize(7, x, y) if *x > aw && *y >= ah);
                    assert!(sent.contains(&Command::Fullscreen(7, true)) && sent.iter().any(bigger), "{sent:?}");
                    // И там есть кнопки: клавиши показываются и прячутся отдельно от обычного режима.
                    let smaller = |sent: &[Command], than: i32| {
                        sent.iter().find_map(|c| if let Command::Resize(7, _, y) = c { Some(*y) } else { None }).filter(|y| *y < than)
                    };
                    let (wide, height) = sent.iter().find_map(|c| if let Command::Resize(7, x, y) = c { Some((*x, *y)) } else { None }).unwrap();
                    let (sent, _) = run(WindowCommand::Keys, w, cx);
                    assert!(smaller(&sent, height).is_some() && root.read(cx).props().toolbar_visible, "{sent:?}");
                    let (sent, _) = run(WindowCommand::Keys, w, cx);
                    assert!(sent.contains(&Command::Resize(7, wide, height)), "{sent:?}");
                    // Страница клавиш у окна своя.
                    run(WindowCommand::Macros, w, cx);
                    assert!(root.read(cx).page == ToolbarPage::Macros && root.read(cx).window_panel == Panel::Keys);
                    run(WindowCommand::Macros, w, cx);
                    let (sent, _) = run(WindowCommand::Terminal, w, cx);
                    assert!(sent.contains(&Command::Fullscreen(7, false)));
                    assert!(lock(&core).active_window().is_none() && lock(&core).hidden_window());
                    // Что бы ни скрыли в окне, клавиши терминала на месте.
                    assert!(root.read(cx).props().toolbar_visible && root.read(cx).page == ToolbarPage::ExtraKeys);
                    root.update(cx, |root, cx| {
                        root.run_ui_output(crate::KeyOutput::ToggleToolbar);
                        assert!(!root.props().toolbar_visible);
                        root.handle(crate::ui_chrome::UiCommand::ShowToolbar, cx);
                        assert!(root.props().toolbar_visible);
                    });
                    let (sent, _) = run(WindowCommand::Window, w, cx);
                    assert!(sent.contains(&Command::Fullscreen(7, true)) && !lock(&core).hidden_window());
                    assert_eq!(lock(&core).active_window(), Some(7));
                    // «Назад» выходит из полного экрана и больше ничего не делает.
                    assert!(root.update(cx, |root, cx| root.back(cx)) && !lock(&core).fullscreen);
                    assert_eq!(lock(&core).active_window(), Some(7));
                    let (sent, _) = run(WindowCommand::Menu, w, cx);
                    assert!(sent.contains(&Command::Resize(7, aw, ah)), "{sent:?}");
                    let (sent, _) = run(WindowCommand::Bar, w, cx);
                    let taller = |c: &Command| matches!(c, Command::Resize(7, _, y) if *y > ah);
                    assert!(sent.iter().any(taller) && root.read(cx).bar_hidden, "без панели окно выше: {sent:?}");
                    let (sent, _) = run(WindowCommand::Bar, w, cx);
                    assert!(sent.contains(&Command::Resize(7, aw, ah)), "полоска вернула кнопки: {sent:?}");
                    // Дальше «Назад» закрывает панель, уходит в терминал, а оттуда сворачивает приложение.
                    run(WindowCommand::More, w, cx);
                    let back = |cx: &mut gpui::App| {
                        let closed = root.update(cx, |root, cx| root.back(cx));
                        (closed, root.read(cx).window_panel == Panel::None, lock(&core).active_window())
                    };
                    assert_eq!([(); 3].map(|_| back(cx)), [(true, true, Some(7)), (true, true, None), (false, true, None)]);
                    run(WindowCommand::Window, w, cx);
                    // Программа просит полный экран сама, как видеоплеер.
                    lock(&core).wayland_event(Event::Fullscreen(7, true));
                    w.draw(cx).clear(cx);
                    assert!(next().contains(&Command::Fullscreen(7, true)));
                    lock(&core).fullscreen = false;

                    let mut c = lock(&core);
                    c.commit_text("ї");
                    c.sessions.active_mut().unwrap().paste_text("a\x1b\nb");
                    let keys: Vec<_> = next()
                        .into_iter()
                        .flat_map(|c| match c {
                            Command::Keys(7, strokes) => strokes,
                            _ => vec![],
                        })
                        .map(|s| s.key)
                        .collect();
                    assert_eq!(keys, [Key::Char('ї'), Key::Char('a'), Key::Code(28), Key::Char('b')]);

                    // Макросы окон отдельные, и Shift при Ctrl не теряется.
                    c.sessions.active_mut().unwrap().press_in_window("CTRL+SHIFT+Z");
                    let mods = Mods { ctrl: true, shift: true, alt: false };
                    assert_eq!(next(), [Command::Keys(7, vec![Stroke { key: Key::Char('z'), mods }])]);
                    assert!(!Arc::ptr_eq(c.macros(), &c.config.macros));

                    // Сначала просьба, потом обрыв. Вкладка уходит вместе с окном.
                    let tab = c.sessions.active().unwrap().id;
                    c.close_session(tab);
                    c.close_session(tab);
                    assert!(matches!(next()[..], [Command::Close(7), Command::Kill(7)]));
                    assert_eq!(c.sessions.len(), 2);
                    c.wayland_event(Event::Closed(7));
                    assert_eq!((c.sessions.len(), c.active_window(), c.quit), (1, None, false));

                    // Окно возвращает ту вкладку, поверх которой открылось, а не соседнюю.
                    let first = c.sessions.active().unwrap().id;
                    c.sessions.add_session(24, 80, 0).unwrap();
                    c.sessions.switch_to_id(first);
                    for id in [8, 9] {
                        c.wayland_event(Event::Opened(id));
                    }
                    assert_eq!(c.last_terminal(), Some(first));
                    for (id, left) in [(9, Some(8)), (8, None)] {
                        c.wayland_event(Event::Closed(id));
                        assert_eq!(c.active_window(), left);
                    }
                    assert_eq!(c.sessions.active().unwrap().id, first);
                    assert_eq!(c.panes.as_ref().unwrap().focused_session_id(), Some(first));
                    drop(c);
                    assert_eq!(UNUSED.lock().unwrap().len(), 1, "память картинки освобождается");
                    w.draw(cx).clear(cx);
                    assert!(UNUSED.lock().unwrap().is_empty());
                    assert!(next().iter().any(|c| matches!(c, Command::Focus(None))));
                })
                .unwrap();
            cx.quit();
        });
    }
}

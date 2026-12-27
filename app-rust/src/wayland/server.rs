//! Композитор Wayland. Работает в своём потоке и ничего не рисует: снимает
//! картинки окон и отдаёт их интерфейсу, а от него получает размер и ввод.
use crate::i18n::tr;
use super::{
    keys::{is_keypad, is_lock, is_modifier, Key, Mods, Press, Stroke},
    ExternalFrame, Picture,
};
use smithay::{
    backend::{
        allocator::{
            dmabuf::{Dmabuf, DmabufMapping, DmabufMappingMode, DmabufSyncFlags, WeakDmabuf},
            Buffer as _, Format, Fourcc, Modifier,
        },
        input::{Axis, AxisSource, ButtonState, InputTime, KeyState},
        renderer::utils::{on_commit_buffer_handler, Buffer, CommitCounter, RendererSurfaceState, RendererSurfaceStateUserData},
    },
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, PopupKind, PopupManager, Window, WindowSurfaceType,
    },
    input::{
        dnd::{DnDGrab, DndGrabHandler, GrabType, Source},
        keyboard::{xkb, FilterResult, KeyboardHandle, Keycode, Layout, XkbConfig},
        pointer::{AxisFrame, ButtonEvent, CursorImageStatus, Focus, MotionEvent, PointerHandle},
        touch::{DownEvent, MotionEvent as TouchMotion, TouchHandle, UpEvent},
        Seat, SeatHandler, SeatState,
    },
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::{
            channel::{self, Channel, Sender},
            generic::Generic,
            EventLoop, Interest, LoopSignal, Mode as Poll, PostAction,
        },
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as Decoration,
            shell::server::xdg_toplevel::State as WindowState,
        },
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_seat::WlSeat, wl_shm, wl_surface::WlSurface},
            Client, Display, DisplayHandle, Resource,
        },
    },
    utils::{Logical, Point, Rectangle, Serial, Size, Transform, SERIAL_COUNTER},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            get_parent, is_sync_subsurface, with_states, with_surface_tree_upward, CompositorClientState,
            CompositorHandler, CompositorState, SurfaceData, TraversalAction,
        },
        dmabuf::{get_dmabuf, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        fractional_scale::{with_fractional_scale, FractionalScaleHandler, FractionalScaleManagerState},
        output::{OutputHandler, OutputManagerState},
        pointer_constraints::PointerConstraintsHandler,
        selection::{
            data_device::{set_data_device_focus, DataDeviceHandler, DataDeviceState, WaylandDndGrabHandler},
            SelectionHandler,
        },
        shell::xdg::{
            decoration::{XdgDecorationHandler, XdgDecorationState},
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
            XdgToplevelSurfaceData,
        },
        shm::{with_buffer_contents, ShmHandler, ShmState},
        viewporter::ViewporterState,
    },
};
use std::{
    collections::HashMap,
    fs, io,
    os::{fd::AsRawFd, unix::{fs::PermissionsExt, net::UnixListener}},
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};

const KEYMAP: &str = include_str!("keymap.xkb");
const CTRL: u32 = 29;
const SHIFT: u32 = 42;
const ALT: u32 = 56;
const CAPS: u32 = 58;
const NUM: u32 = 69;

pub type WindowId = u64;

/// Картинка одной поверхности. Координаты — от угла окна, в точках композитора.
#[derive(Clone)]
pub struct Layer {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub picture: Arc<Picture>,
}

pub enum Event {
    Opened(WindowId),
    Title(WindowId, String),
    /// Новый кадр: размер окна и слои снизу вверх.
    Frame(WindowId, (f32, f32), Vec<Layer>),
    /// Программа сама просит полный экран или выходит из него.
    Fullscreen(WindowId, bool),
    Closed(WindowId),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Touch {
    Down,
    Move,
    Up,
    Cancel,
}

/// Кнопка мыши, код из `linux/input-event-codes.h`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left = 0x110,
    Right = 0x111,
    Middle = 0x112,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Место под окно в точках композитора.
    Resize(WindowId, i32, i32),
    Focus(Option<WindowId>),
    /// Кадр показан, программа может рисовать следующий.
    Shown(WindowId),
    /// Нажатия для окна; без фокуса они пропадают, а не уходят в чужое окно.
    Keys(WindowId, Vec<Stroke>),
    /// Клавиша настоящей клавиатуры: окно узнаёт и о нажатии, и об отпускании.
    Press(WindowId, Press),
    /// Приложение ушло с экрана: отпускает всё, что было зажато.
    ReleaseKeys,
    Touch(WindowId, Touch, f64, f64),
    /// Указатель мыши, в точках композитора.
    Point(WindowId, f64, f64),
    /// Кнопка там, где стоит указатель.
    Button(WindowId, Button, bool),
    /// Прокрутка в точке, в точках композитора.
    Scroll(WindowId, f64, f64, f64, f64, AxisSource),
    /// Пальцы подняты: дальше программа прокручивает по инерции.
    ScrollEnd(WindowId),
    /// Пикселей экрана в точке композитора.
    Scale(f64),
    Fullscreen(WindowId, bool),
    Close(WindowId),
    /// Обрывает связь с программой, которая не закрылась сама.
    Kill(WindowId),
    Stop,
}

struct Entry {
    id: WindowId,
    window: Window,
    title: String,
    configured: bool,
}

/// Снимок поверхности и коммит, с которого он сделан.
type Snapshot = Mutex<Option<(CommitCounter, Rectangle<f64, Logical>, Arc<Picture>)>>;

struct State {
    display: DisplayHandle,
    signal: LoopSignal,
    started: Instant,
    scale: f64,
    emit: Box<dyn FnMut(Event) + Send>,
    windows: Vec<Entry>,
    next_id: WindowId,
    focus: Option<WindowId>,
    /// Место под окно, известное последним: с него начинает новое окно.
    area: Size<i32, Logical>,
    /// Меню, которые закрываются касанием мимо них.
    menus: Vec<PopupSurface>,
    /// Касание идёт указателем: программа не умеет `wl_touch`.
    pointing: bool,
    /// Кнопка мыши, которую держит программа.
    pressed: Vec<Button>,
    chars: HashMap<char, (u32, u32, bool)>,
    /// Зажатые на настоящей клавиатуре клавиши: код от ядра и то, что получила программа.
    held: Vec<(u32, u32)>,
    output: Output,
    popups: PopupManager,
    compositor: CompositorState,
    shell: XdgShellState,
    shm: ShmState,
    dmabuf: DmabufState,
    /// Сюда видеокарта возвращает прочитанные буферы.
    back: Sender<Buffer>,
    seats: SeatState<Self>,
    data_device: DataDeviceState,
    keyboard: KeyboardHandle<Self>,
    pointer: PointerHandle<Self>,
    touch: TouchHandle<Self>,
}

#[derive(Default)]
struct ClientState {
    compositor: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

/// Запускает композитор на сокете `socket`. `scale` — пикселей экрана в одной точке.
pub fn start(
    socket: &Path,
    scale: f64,
    emit: impl FnMut(Event) + Send + 'static,
) -> io::Result<Sender<Command>> {
    // Старый файл остаётся после падения приложения. Второй копии у него нет.
    let _ = fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    write_xkb_stub(&socket.with_file_name("xkb"))?;
    let (tx, rx) = channel::channel();
    std::thread::Builder::new().name("wayland".into()).spawn(move || {
        if let Err(e) = run(listener, rx, scale, Box::new(emit)) {
            log::error!("Wayland: {e}");
        }
    })?;
    Ok(tx)
}

/// smithay создаёт клавиатуру только по системным файлам раскладок, а их здесь нет.
/// Пустая заглушка нужна до загрузки встроенной раскладки.
/// Имя раскладки обязательно: smithay пишет его в журнал и падает, если его нет.
fn write_xkb_stub(root: &Path) -> io::Result<()> {
    for (dir, text) in [
        ("rules", "! model = keycodes types compat symbols\n  * = god god god god\n"),
        ("keycodes", "xkb_keycodes \"god\" { minimum = 8; maximum = 255; <A> = 38; };\n"),
        ("types", "xkb_types \"god\" { type \"ONE_LEVEL\" { modifiers = none; level_name[1] = \"Any\"; }; };\n"),
        ("compat", "xkb_compatibility \"god\" { };\n"),
        ("symbols", "xkb_symbols \"god\" { name[Group1] = \"god\"; key <A> { [ a ] }; };\n"),
    ] {
        fs::create_dir_all(root.join(dir))?;
        fs::write(root.join(dir).join("god"), text)?;
    }
    std::env::set_var("XKB_CONFIG_ROOT", root);
    Ok(())
}

fn run(
    listener: UnixListener,
    commands: Channel<Command>,
    scale: f64,
    emit: Box<dyn FnMut(Event) + Send>,
) -> Result<(), Box<dyn std::error::Error>> {
    keep_frames();
    let mut events: EventLoop<State> = EventLoop::try_new()?;
    let display: Display<State> = Display::new()?;
    let dh = display.handle();
    let mut seats = SeatState::new();
    let mut seat = seats.new_wl_seat(&dh, "god");
    let stub = XkbConfig { rules: "god", model: "god", layout: "god", ..Default::default() };
    let keyboard = seat.add_keyboard(stub, 400, 30)?;
    let (pointer, touch) = (seat.add_pointer(), seat.add_touch());
    let output = Output::new(
        "phone".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Android".into(),
            model: "God Terminal".into(),
            serial_number: String::new(),
        },
    );
    output.create_global::<State>(&dh);
    let mode = Mode { size: (1080, 1920).into(), refresh: 60_000 };
    output.change_current_state(Some(mode), Some(Transform::Normal), Some(Scale::Fractional(scale)), None);
    output.set_preferred(mode);
    OutputManagerState::new_with_xdg_output::<State>(&dh);
    ViewporterState::new::<State>(&dh);
    FractionalScaleManagerState::new::<State>(&dh);
    XdgDecorationState::new::<State>(&dh);

    // Буферы отдаёт `libvulkan-god.so`. `GOD_DMABUF=0` оставляет программам только обычную память.
    let mut dmabuf = DmabufState::new();
    if std::env::var_os("GOD_DMABUF").is_none_or(|v| v != "0") {
        let formats = [Fourcc::Argb8888, Fourcc::Xrgb8888].map(|code| Format { code, modifier: Modifier::Linear });
        dmabuf.create_global::<State>(&dh, formats);
    }

    let (back, returned) = channel::channel();

    let mut state = State {
        dmabuf,
        back,
        signal: events.get_signal(),
        started: Instant::now(),
        scale,
        emit,
        windows: Vec::new(),
        next_id: 1,
        focus: None,
        area: (640, 900).into(),
        menus: Vec::new(),
        pointing: false,
        pressed: Vec::new(),
        chars: characters(),
        held: Vec::new(),
        output,
        popups: PopupManager::default(),
        compositor: CompositorState::new_v6::<State>(&dh),
        shell: XdgShellState::new::<State>(&dh),
        shm: ShmState::new::<State>(&dh, vec![]),
        data_device: DataDeviceState::new::<State>(&dh),
        seats,
        keyboard,
        pointer,
        touch,
        display: dh,
    };
    state.keyboard.clone().set_keymap_from_string(&mut state, KEYMAP.into())?;
    let handle = events.handle();
    handle.insert_source(Generic::new(listener, Interest::READ, Poll::Level), |_, listener, state| {
        while let Ok((stream, _)) = listener.accept() {
            if let Err(e) = state.display.insert_client(stream, Arc::new(ClientState::default())) {
                log::error!("Wayland: программа не подключена: {e}");
            }
        }
        Ok(PostAction::Continue)
    })?;
    handle.insert_source(Generic::new(display, Interest::READ, Poll::Level), |_, display, state| {
        // SAFETY: `Display` живёт до конца цикла событий и здесь не удаляется.
        unsafe { display.get_mut() }.dispatch_clients(state)?;
        Ok(PostAction::Continue)
    })?;
    // Буфер возвращается программе, когда его удаляют в этом потоке.
    handle.insert_source(returned, |_, _, _| ()).map_err(|e| e.error)?;
    handle
        .insert_source(commands, |event, _, state| match event {
            channel::Event::Msg(command) => state.command(command),
            channel::Event::Closed => state.signal.stop(),
        })
        .map_err(|e| e.error)?;
    events.run(None, &mut state, |state| {
        state.popups.cleanup();
        state.menus.retain(|m| m.alive());
        let _ = state.display.flush_clients();
    })?;
    Ok(())
}

/// Символ → клавиша, раскладка и нужен ли Shift.
fn characters() -> HashMap<char, (u32, u32, bool)> {
    let mut out = HashMap::new();
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let Some(keymap) = xkb::Keymap::new_from_string(
        &context,
        KEYMAP.into(),
        xkb::KEYMAP_FORMAT_TEXT_V1,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    ) else {
        return out;
    };
    for layout in 0..keymap.num_layouts() {
        // Обычные клавиши: от верхнего ряда до пробела и клавиша рядом с левым Shift.
        for code in (2..=57).chain([86]) {
            for level in 0..2 {
                for sym in keymap.key_get_syms_by_level(Keycode::new(code + 8), layout, level) {
                    if let Some(ch) = char::from_u32(xkb::keysym_to_utf32(*sym)).filter(|c| !c.is_control()) {
                        out.entry(ch).or_insert((code, layout, level == 1));
                    }
                }
            }
        }
    }
    out
}

impl State {
    fn time(&self) -> InputTime {
        InputTime::from_micros(self.started.elapsed().as_micros() as u64)
    }

    fn entry(&self, id: WindowId) -> Option<&Entry> {
        self.windows.iter().find(|w| w.id == id)
    }

    fn toplevel(&self, id: WindowId) -> Option<ToplevelSurface> {
        self.entry(id)?.window.toplevel().cloned()
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Resize(id, w, h) => self.resize(id, w.max(1), h.max(1)),
            Command::Focus(id) => self.set_focus(id),
            Command::Shown(id) => {
                let time = self.started.elapsed();
                if let Some(w) = self.entry(id) {
                    w.window.send_frame(&self.output, time, None, |_, _| Some(self.output.clone()));
                }
            }
            Command::Keys(id, strokes) if self.focus == Some(id) => {
                // Зажатый на клавиатуре Shift не должен менять готовый текст.
                let mods: Vec<u32> = self.held.iter().filter(|k| is_modifier(k.0)).map(|k| k.1).collect();
                mods.iter().for_each(|&code| self.key(code, KeyState::Released));
                if self.keyboard.modifier_state().caps_lock {
                    self.tap(CAPS);
                }
                strokes.into_iter().for_each(|s| self.stroke(s));
                mods.iter().for_each(|&code| self.key(code, KeyState::Pressed));
            }
            Command::Keys(..) => {}
            Command::Press(id, press) if !press.down || self.focus == Some(id) => self.press(press),
            Command::Press(..) => {}
            Command::ReleaseKeys => self.release_keys(),
            Command::Touch(id, phase, x, y) => self.touched(id, phase, (x, y).into()),
            Command::Point(id, x, y) => {
                self.point(id, (x, y).into());
                self.pointer.clone().frame(self);
            }
            Command::Button(id, button, pressed) => self.mouse_button(id, button, pressed),
            Command::Scroll(id, x, y, dx, dy, source) => {
                self.point(id, (x, y).into());
                let mut frame = AxisFrame::new(self.time()).source(source);
                for (axis, v) in [(Axis::Horizontal, dx), (Axis::Vertical, dy)] {
                    frame = frame.value(axis, v);
                    // Щелчок колеса — 15 точек и 120 долей.
                    if source == AxisSource::Wheel && v != 0.0 {
                        frame = frame.v120(axis, (v * 8.0).round() as i32);
                    }
                }
                self.axis(frame);
            }
            Command::ScrollEnd(id) if self.entry(id).is_some() => {
                let frame = AxisFrame::new(self.time()).source(AxisSource::Finger);
                self.axis(frame.stop(Axis::Horizontal).stop(Axis::Vertical));
            }
            Command::ScrollEnd(_) => {}
            Command::Scale(scale) => self.rescale(scale),
            Command::Fullscreen(id, on) => {
                let Some(entry) = self.entry(id) else { return };
                let Some(toplevel) = entry.window.toplevel() else { return };
                set_fullscreen(toplevel, on);
                if entry.configured {
                    toplevel.send_pending_configure();
                }
            }
            Command::Close(id) => {
                if let Some(t) = self.toplevel(id) {
                    t.send_close();
                }
            }
            Command::Kill(id) => {
                if let Some(client) = self.toplevel(id).and_then(|t| t.wl_surface().client()) {
                    client.kill(&self.display, smithay::reexports::wayland_server::backend::protocol::ProtocolError {
                        code: 0,
                        object_id: 0,
                        object_interface: "wl_display".into(),
                        message: tr("окно закрыто", "the window is closed").into(),
                    });
                }
                // Программа узнает об ошибке позже, а вкладка закрывается сразу.
                self.forget(id);
            }
            Command::Stop => self.signal.stop(),
        }
    }

    fn forget(&mut self, id: WindowId) {
        let known = self.windows.len();
        self.windows.retain(|w| w.id != id);
        if self.windows.len() < known {
            (self.emit)(Event::Closed(id));
        }
    }

    fn resize(&mut self, id: WindowId, w: i32, h: i32) {
        let pixels = |v: i32| (f64::from(v) * self.scale).round() as i32;
        let mode = Mode { size: (pixels(w), pixels(h)).into(), refresh: 60_000 };
        if self.output.current_mode() != Some(mode) {
            self.output.change_current_state(Some(mode), None, None, None);
        }
        self.area = (w, h).into();
        let Some(entry) = self.windows.iter().find(|w| w.id == id) else { return };
        let Some(toplevel) = entry.window.toplevel() else { return };
        fit(toplevel, self.area);
        if entry.configured {
            toplevel.send_pending_configure();
        }
    }

    fn set_focus(&mut self, id: Option<WindowId>) {
        if self.focus != id {
            self.release_keys();
        }
        self.focus = id;
        for w in &self.windows {
            if let Some(t) = w.window.toplevel() {
                t.with_pending_state(|s| {
                    if Some(w.id) == id {
                        s.states.set(WindowState::Activated)
                    } else {
                        s.states.unset(WindowState::Activated)
                    }
                });
                if w.configured {
                    t.send_pending_configure();
                }
            }
        }
        self.focus_keyboard();
    }

    /// Клавиатура достаётся верхнему меню, а без него — самому окну.
    fn focus_keyboard(&mut self) {
        let window = self.focus.and_then(|id| self.toplevel(id)).map(|t| t.wl_surface().clone());
        let menu = self.menus.iter().rev().find(|m| {
            m.alive() && find_popup_root_surface(&PopupKind::Xdg((*m).clone())).ok() == window
        });
        let target = menu.map(|m| m.wl_surface().clone()).or(window);
        let keyboard = self.keyboard.clone();
        keyboard.set_focus(self, target, SERIAL_COUNTER.next_serial());
    }

    fn key(&mut self, code: u32, state: KeyState) {
        let (keyboard, time) = (self.keyboard.clone(), self.time());
        let serial = SERIAL_COUNTER.next_serial();
        keyboard.input::<(), _>(self, Keycode::new(code + 8), state, serial, time, |_, _, _| FilterResult::Forward);
    }

    fn tap(&mut self, code: u32) {
        self.key(code, KeyState::Pressed);
        self.key(code, KeyState::Released);
    }

    fn release_keys(&mut self) {
        for (_, code) in std::mem::take(&mut self.held).into_iter().rev() {
            self.key(code, KeyState::Released);
        }
    }

    fn set_layout(&mut self, layout: u32) {
        let keyboard = self.keyboard.clone();
        keyboard.with_xkb_state(self, |mut xkb| {
            if xkb.xkb().lock().unwrap().active_layout() != Layout(layout) {
                xkb.set_layout(Layout(layout));
            }
        });
    }

    /// Повтор зажатой клавиши программа делает сама.
    fn press(&mut self, press: Press) {
        let known = self.held.iter().position(|k| k.0 == press.scan);
        if !press.down {
            if let Some((_, code)) = known.map(|i| self.held.remove(i)) {
                self.key(code, KeyState::Released);
            }
            return;
        }
        if known.is_some() {
            return;
        }
        let mut code = press.scan;
        if !is_modifier(code) && !is_lock(code) {
            // Замки Android переключаются и вне окна.
            let now = self.keyboard.modifier_state();
            for (_, lock) in [(now.caps_lock != press.caps, CAPS), (now.num_lock != press.num, NUM)].iter().filter(|l| l.0) {
                self.tap(*lock);
            }
            let shortcut = now.ctrl || now.alt || now.logo;
            let found = press.ch.filter(|_| !is_keypad(code)).and_then(|ch| Some((ch, *self.chars.get(&ch)?)));
            match found {
                // Сочетания вроде Ctrl+C работают и при русской раскладке.
                Some((ch, _)) if shortcut && !ch.is_ascii() => self.set_layout(0),
                Some((ch, (key, _, upper))) if key != code && upper != now.shift && !shortcut => {
                    // На этой клавиатуре символ набирают иначе, чем в раскладке окна.
                    return self.type_char(ch);
                }
                Some((_, (key, layout, _))) => {
                    self.set_layout(layout);
                    code = key;
                }
                None if shortcut => self.set_layout(0),
                None => {}
            }
        }
        self.held.push((press.scan, code));
        self.key(code, KeyState::Pressed);
    }

    fn type_char(&mut self, ch: char) {
        if let Some(id) = self.focus {
            self.command(Command::Keys(id, vec![Stroke { key: Key::Char(ch), mods: Mods::default() }]));
        }
    }

    fn stroke(&mut self, stroke: Stroke) {
        let Mods { mut shift, ctrl, alt } = stroke.mods;
        let code = match stroke.key {
            Key::Code(code) => code,
            Key::Char(ch) => {
                let Some(&(code, layout, upper)) = self.chars.get(&ch) else {
                    log::warn!("Wayland: нет клавиши для {ch:?}");
                    return;
                };
                shift |= upper;
                self.set_layout(layout);
                code
            }
        };
        let held = [(ctrl, CTRL), (alt, ALT), (shift, SHIFT)];
        for (_, code) in held.iter().filter(|k| k.0) {
            self.key(*code, KeyState::Pressed);
        }
        self.tap(code);
        for (_, code) in held.iter().rev().filter(|k| k.0) {
            self.key(*code, KeyState::Released);
        }
    }

    /// Поверхность под точкой окна и точка в координатах его буфера.
    fn under(
        &self,
        id: WindowId,
        at: Point<f64, Logical>,
    ) -> (Point<f64, Logical>, Option<(WlSurface, Point<f64, Logical>)>) {
        let Some(entry) = self.entry(id) else { return (at, None) };
        let at = at + entry.window.geometry().loc.to_f64();
        let found = entry.window.surface_under(at, WindowSurfaceType::ALL);
        (at, found.map(|(surface, loc)| (surface, loc.to_f64())))
    }

    fn point(&mut self, id: WindowId, at: Point<f64, Logical>) {
        let (location, focus) = self.under(id, at);
        let (pointer, time) = (self.pointer.clone(), self.time());
        let event = MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time };
        pointer.motion(self, focus, &event);
    }

    fn button(&mut self, button: Button, state: ButtonState) {
        let (pointer, time) = (self.pointer.clone(), self.time());
        let serial = SERIAL_COUNTER.next_serial();
        pointer.button(self, &ButtonEvent { serial, time, button: button as u32, state });
        pointer.frame(self);
    }

    fn mouse_button(&mut self, id: WindowId, button: Button, pressed: bool) {
        if !pressed {
            // Нажатие могло уйти на закрытие меню, тогда отпускать нечего.
            if let Some(i) = self.pressed.iter().position(|b| *b == button) {
                self.pressed.remove(i);
                self.button(button, ButtonState::Released);
            }
            return;
        }
        let under = self.pointer.current_focus();
        if self.entry(id).is_none() || self.dismiss_menus(under.as_ref()) {
            return;
        }
        self.pressed.push(button);
        self.button(button, ButtonState::Pressed);
    }

    fn axis(&mut self, frame: AxisFrame) {
        let pointer = self.pointer.clone();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    /// Меняет масштаб у открытых окон. Новый размер вкладки приходит следом.
    fn rescale(&mut self, scale: f64) {
        self.scale = scale;
        self.output.change_current_state(None, None, Some(Scale::Fractional(scale)), None);
        for entry in &self.windows {
            entry.window.with_surfaces(|_, states| {
                with_fractional_scale(states, |s| s.set_preferred_scale(scale));
            });
        }
    }

    /// Закрывает меню, если коснулись не его. Возвращает, было ли что закрывать.
    fn dismiss_menus(&mut self, touched: Option<&WlSurface>) -> bool {
        let mut root = touched.cloned();
        while let Some(parent) = root.as_ref().and_then(get_parent) {
            root = Some(parent);
        }
        if self.menus.is_empty() || self.menus.iter().any(|m| Some(m.wl_surface()) == root.as_ref()) {
            return false;
        }
        for menu in std::mem::take(&mut self.menus).into_iter().rev() {
            let menu = PopupKind::Xdg(menu);
            if let Ok(root) = find_popup_root_surface(&menu) {
                let _ = PopupManager::dismiss_popup(&root, &menu);
            }
        }
        self.focus_keyboard();
        true
    }

    fn touched(&mut self, id: WindowId, phase: Touch, at: Point<f64, Logical>) {
        let (location, focus) = self.under(id, at);
        let (touch, slot, time) = (self.touch.clone(), Some(0).into(), self.time());
        if phase == Touch::Down {
            if self.dismiss_menus(focus.as_ref().map(|f| &f.0)) {
                return;
            }
            let client = focus.as_ref().and_then(|(surface, _)| surface.client());
            self.pointing = client.is_some_and(|c| touch.client_touch(&c).next().is_none());
        }
        if self.pointing {
            if phase != Touch::Cancel {
                self.point(id, at);
            }
            match phase {
                Touch::Down => self.button(Button::Left, ButtonState::Pressed),
                Touch::Move => self.pointer.clone().frame(self),
                Touch::Up | Touch::Cancel => self.button(Button::Left, ButtonState::Released),
            }
            return;
        }
        let serial = SERIAL_COUNTER.next_serial();
        match phase {
            Touch::Down => touch.down(self, focus, &DownEvent { slot, location, serial, time }),
            Touch::Move => touch.motion(self, focus, &TouchMotion { slot, location, time }),
            Touch::Up => touch.up(self, &UpEvent { slot, serial, time }),
            Touch::Cancel => return touch.cancel(self),
        }
        touch.frame(self);
    }

    /// Собирает картинку окна вместе с его меню.
    fn send_frame(&mut self, index: usize) {
        let entry = &self.windows[index];
        let Some(surface) = entry.window.toplevel().map(|t| t.wl_surface().clone()) else { return };
        let geometry = entry.window.geometry();
        let mut layers = Vec::new();
        collect(&surface, Point::default() - geometry.loc, &self.back, &mut layers);
        // Первым идёт верхнее меню, а рисовать его нужно последним.
        let menus: Vec<_> = PopupManager::popups_for_surface(&surface).collect();
        for (menu, at) in menus.into_iter().rev() {
            collect(menu.wl_surface(), at - menu.geometry().loc, &self.back, &mut layers);
        }
        let size = (geometry.size.w as f32, geometry.size.h as f32);
        (self.emit)(Event::Frame(entry.id, size, layers));
    }

    fn index_of(&self, root: &WlSurface) -> Option<usize> {
        self.windows.iter().position(|w| w.window.toplevel().is_some_and(|t| t.wl_surface() == root))
    }

    /// Первый ответ программе: после него она начинает рисовать.
    fn configure(&mut self, surface: &WlSurface) {
        if let Some(entry) = self.windows.iter_mut().find(|w| {
            !w.configured && w.window.toplevel().is_some_and(|t| t.wl_surface() == surface)
        }) {
            entry.configured = true;
            if let Some(t) = entry.window.toplevel() {
                fit(t, self.area);
                t.send_configure();
            }
        }
        if let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface) {
            if !popup.is_initial_configure_sent() {
                let _ = popup.send_configure();
            }
        }
    }

    /// Сдвигает меню так, чтобы оно поместилось в окне.
    fn place(&self, popup: &PopupSurface) {
        let kind = PopupKind::Xdg(popup.clone());
        let Some(index) = find_popup_root_surface(&kind).ok().and_then(|root| self.index_of(&root)) else {
            return;
        };
        let Some(toplevel) = self.windows[index].window.toplevel() else { return };
        let size = toplevel.with_pending_state(|s| s.bounds).unwrap_or_default();
        let window = self.windows[index].window.geometry().size;
        let size = if size.is_empty() { window } else { size };
        let mut area = Rectangle::from_size(size);
        // Маленькое окно стоит посередине вкладки, меню доступна вся вкладка.
        area.loc -= Point::from((((size.w - window.w) / 2).max(0), ((size.h - window.h) / 2).max(0)));
        area.loc -= get_popup_toplevel_coords(&kind);
        popup.with_pending_state(|s| s.geometry = s.positioner.get_unconstrained_geometry(area));
    }

    fn fullscreen_asked(&mut self, surface: &ToplevelSurface, on: bool) {
        let Some(index) = self.index_of(surface.wl_surface()) else { return };
        set_fullscreen(surface, on);
        let entry = &self.windows[index];
        // До первого кадра ответ уйдёт вместе с начальным размером.
        if entry.configured {
            surface.send_configure();
        }
        (self.emit)(Event::Fullscreen(entry.id, on));
    }

    fn retitle(&mut self, surface: &ToplevelSurface) {
        let title = with_states(surface.wl_surface(), |states| {
            let data = states.data_map.get::<XdgToplevelSurfaceData>()?.lock().ok()?;
            data.title.clone().filter(|t| !t.is_empty()).or_else(|| data.app_id.clone())
        });
        let Some(index) = self.index_of(surface.wl_surface()) else { return };
        let entry = &mut self.windows[index];
        if let Some(title) = title.filter(|t| *t != entry.title) {
            entry.title.clone_from(&title);
            (self.emit)(Event::Title(entry.id, title));
        }
    }
}

fn fit(toplevel: &ToplevelSurface, area: Size<i32, Logical>) {
    // Диалог сам знает свой размер, а окно занимает всю вкладку.
    let fill = toplevel.parent().is_none();
    toplevel.with_pending_state(|s| {
        s.bounds = Some(area);
        if fill {
            s.size = Some(area);
            s.states.set(WindowState::Maximized);
        }
    });
}

fn set_fullscreen(toplevel: &ToplevelSurface, on: bool) {
    toplevel.with_pending_state(|s| {
        if on {
            s.states.set(WindowState::Fullscreen)
        } else {
            s.states.unset(WindowState::Fullscreen)
        }
    });
}

/// Добавляет картинки поверхности и её частей, снизу вверх.
fn collect(root: &WlSurface, at: Point<i32, Logical>, back: &Sender<Buffer>, layers: &mut Vec<Layer>) {
    let view = |states: &SurfaceData| {
        let data = states.data_map.get::<RendererSurfaceStateUserData>()?;
        data.lock().unwrap().view()
    };
    with_surface_tree_upward(
        root,
        at,
        |_, states, at| match view(states) {
            Some(view) => TraversalAction::DoChildren(*at + view.offset),
            None => TraversalAction::SkipChildren,
        },
        |_, states, at| {
            let Some(view) = view(states) else { return };
            let Some(picture) = snapshot(states, back) else { return };
            let at = *at + view.offset;
            layers.push(Layer {
                x: at.x as f32,
                y: at.y as f32,
                w: view.dst.w as f32,
                h: view.dst.h as f32,
                picture,
            });
        },
        |_, _, _| true,
    );
}

fn snapshot(states: &SurfaceData, back: &Sender<Buffer>) -> Option<Arc<Picture>> {
    let state = states.data_map.get::<RendererSurfaceStateUserData>()?.lock().unwrap();
    let (commit, src) = (state.current_commit(), state.view()?.src);
    states.data_map.insert_if_missing_threadsafe(Snapshot::default);
    let mut last = states.data_map.get::<Snapshot>()?.lock().unwrap();
    if let Some((c, s, picture)) = &*last {
        if (*c, *s) == (commit, src) {
            return Some(picture.clone());
        }
    }
    let picture = Arc::new(copy(&state, src, back)?);
    *last = Some((commit, src, picture.clone()));
    Some(picture)
}

/// Wayland присылает цвета, умноженные на прозрачность, а GPUI умножает их сам.
fn straight_alpha(px: &mut [u8]) {
    let a = u32::from(px[3]);
    if a != 0 && a != 255 {
        for c in &mut px[..3] {
            *c = (u32::from(*c) * 255 / a).min(255) as u8;
        }
    }
}

/// Просит память не отдавать кадры системе сразу: заново выделенный кадр в 8 МБ
/// ядро обнуляет постранично, и это занимает больше времени, чем само копирование.
fn keep_frames() {
    extern "C" {
        fn mallopt(option: libc::c_int, value: libc::c_int) -> libc::c_int;
    }
    const DECAY_TIME: libc::c_int = -100;
    const CACHE_SIZE_MAX: libc::c_int = -201;
    // SAFETY: настройки можно менять в любой момент, неизвестную mallopt просто отклонит.
    unsafe {
        mallopt(DECAY_TIME, 1);
        mallopt(CACHE_SIZE_MAX, 32 << 20);
    }
}

/// Буферы видеокарты, уже видимые процессору. Программа рисует в них по кругу.
static MAPPED: Mutex<Vec<(WeakDmabuf, DmabufMapping)>> = Mutex::new(Vec::new());
/// Номера буферов для видеокарты: по ним она узнаёт уже знакомую память.
static NUMBERED: Mutex<(u64, Vec<(WeakDmabuf, u64)>)> = Mutex::new((0, Vec::new()));

/// Отдаёт кадр видеокарте без копирования. `None`, если она его не возьмёт.
fn share_dmabuf(buffer: &Dmabuf, hold: Arc<Held>, scale: f64, src: Rectangle<f64, Logical>) -> Option<Picture> {
    let size = buffer.size();
    let (x, y, w, h) = visible((size.w, size.h), scale, src)?;
    let (stride, offset) = (buffer.strides().next()?, buffer.offsets().next()?);
    let fd = buffer.handles().next()?;
    // Программа могла назвать любые размеры, поэтому сверяем их с настоящим буфером.
    let need = u64::from(offset) + u64::from(stride) * u64::try_from(size.h).ok()?;
    // SAFETY: дескриптор открыт, пока жив `buffer`.
    let have = unsafe { libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_END) };
    if buffer.num_planes() != 1 || u64::from(stride) < size.w as u64 * 4 || u64::try_from(have).ok()? < need {
        return None;
    }
    let number = {
        let mut numbered = NUMBERED.lock().unwrap_or_else(|e| e.into_inner());
        let (last, known) = &mut *numbered;
        known.retain(|(b, _)| !b.is_gone());
        let weak = buffer.weak();
        match known.iter().find(|(b, _)| *b == weak) {
            Some((_, n)) => *n,
            None => {
                *last += 1;
                known.push((weak, *last));
                *last
            }
        }
    };
    Picture::from_gpu(ExternalFrame {
        buffer: number,
        fd: fd.try_clone_to_owned().ok()?,
        size: (size.w as u32, size.h as u32),
        stride,
        offset,
        opaque: buffer.format().code == Fourcc::Xrgb8888,
        crop: (x as u32, y as u32, w as u32, h as u32),
        hold,
        gone: {
            let weak = buffer.weak();
            Arc::new(move || weak.is_gone())
        },
    })
}

/// Буфер, который ещё читает видеокарта. Вернуть его программе может только поток композитора.
struct Held(Option<Buffer>, Sender<Buffer>);

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(buffer) = self.0.take() {
            let _ = self.1.send(buffer);
        }
    }
}

/// Видимая часть буфера в его точках: x, y, ширина, высота.
fn visible((width, height): (i32, i32), scale: f64, src: Rectangle<f64, Logical>) -> Option<(usize, usize, usize, usize)> {
    let pixels = |v: f64, max: i32| ((v * scale).round() as i32).clamp(0, max);
    let (x0, y0) = (pixels(src.loc.x, width), pixels(src.loc.y, height));
    let (x1, y1) = (pixels(src.loc.x + src.size.w, width), pixels(src.loc.y + src.size.h, height));
    let (w, h) = (usize::try_from(x1 - x0).ok()?, usize::try_from(y1 - y0).ok()?);
    (w > 0 && h > 0).then_some((x0 as usize, y0 as usize, w, h))
}

/// Копирует видимую часть буфера видеокарты.
fn copy_dmabuf(buffer: &Dmabuf, scale: f64, src: Rectangle<f64, Logical>) -> Option<Picture> {
    let mut mapped = MAPPED.lock().unwrap_or_else(|e| e.into_inner());
    mapped.retain(|(b, _)| !b.is_gone());
    let weak = buffer.weak();
    if !mapped.iter().any(|(b, _)| *b == weak) {
        let mapping = buffer
            .map_plane(0, DmabufMappingMode::READ)
            .inspect_err(|e| log::warn!("Wayland: буфер видеокарты не читается: {e}"))
            .ok()?;
        mapped.push((weak.clone(), mapping));
    }
    let mapping = &mapped.iter().find(|(b, _)| *b == weak)?.1;
    // Без синхронизации процессор увидел бы старые строки из своего кэша.
    buffer.sync_plane(0, DmabufSyncFlags::START | DmabufSyncFlags::READ).ok()?;
    let size = buffer.size();
    let data = Pixels {
        size: (size.w, size.h),
        offset: 0,
        stride: buffer.strides().next()? as i32,
        opaque: buffer.format().code == Fourcc::Xrgb8888,
    };
    let picture = copy_pixels(mapping.ptr().cast(), mapping.length(), data, scale, src);
    let _ = buffer.sync_plane(0, DmabufSyncFlags::END | DmabufSyncFlags::READ);
    picture
}

struct Pixels {
    size: (i32, i32),
    offset: i32,
    stride: i32,
    opaque: bool,
}

/// Копирует видимую часть буфера в BGRA без умножения на прозрачность.
fn copy(state: &RendererSurfaceState, src: Rectangle<f64, Logical>, back: &Sender<Buffer>) -> Option<Picture> {
    let scale = f64::from(state.buffer_scale());
    let buffer = state.buffer()?;
    if let Ok(dmabuf) = get_dmabuf(buffer) {
        let hold = Arc::new(Held(Some(buffer.clone()), back.clone()));
        return share_dmabuf(dmabuf, hold, scale, src).or_else(|| copy_dmabuf(dmabuf, scale, src));
    }
    with_buffer_contents(buffer, |ptr, len, data| {
        let opaque = data.format == wl_shm::Format::Xrgb8888;
        let data = Pixels { size: (data.width, data.height), offset: data.offset, stride: data.stride, opaque };
        copy_pixels(ptr, len, data, scale, src)
    })
    .ok()?
}

fn copy_pixels(ptr: *const u8, len: usize, data: Pixels, scale: f64, src: Rectangle<f64, Logical>) -> Option<Picture> {
    let (x0, y0, w, h) = visible(data.size, scale, src)?;
    let (offset, stride) = (usize::try_from(data.offset).ok()?, usize::try_from(data.stride).ok()?);
    let start = |row: usize| offset + (y0 + row) * stride + x0 * 4;
    if start(h - 1) + w * 4 > len {
        return None;
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for row in 0..h {
        // SAFETY: конец последней строки проверен выше, память держит вызывающий.
        let line = unsafe { std::slice::from_raw_parts(ptr.add(start(row)), w * 4) };
        out.extend_from_slice(line);
        let line = &mut out[row * w * 4..];
        if data.opaque {
            line.chunks_exact_mut(4).for_each(|px| px[3] = 255);
        } else if line.chunks_exact(4).fold(255, |all, px| all & px[3]) != 255 {
            line.chunks_exact_mut(4).for_each(straight_alpha);
        }
    }
    Picture::from_bgra(w as u32, h as u32, out)
}

impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().expect("все программы подключает `run`").compositor
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.popups.commit(surface);
        if is_sync_subsurface(surface) {
            return;
        }
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        self.configure(&root);
        self.output.enter(surface);
        if let Some(popup) = self.popups.find_popup(&root) {
            match find_popup_root_surface(&popup) {
                Ok(toplevel) => root = toplevel,
                Err(_) => return,
            }
        }
        if let Some(index) = self.index_of(&root) {
            self.windows[index].window.on_commit();
            self.send_frame(index);
        }
    }
}

impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.shell
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let id = self.next_id;
        self.next_id += 1;
        let window = Window::new_wayland_window(surface);
        self.windows.push(Entry { id, window, title: String::new(), configured: false });
        (self.emit)(Event::Opened(id));
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(index) = self.index_of(surface.wl_surface()) {
            self.forget(self.windows[index].id);
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, _: PositionerState) {
        self.place(&surface);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    fn popup_destroyed(&mut self, surface: PopupSurface) {
        self.menus.retain(|m| *m != surface);
        self.focus_keyboard();
        // Меню закрыто: окно нужно перерисовать без него.
        self.popups.cleanup();
        if let Some(index) = self.focus.and_then(|id| self.windows.iter().position(|w| w.id == id)) {
            self.send_frame(index);
        }
    }

    fn grab(&mut self, surface: PopupSurface, _: WlSeat, _: Serial) {
        self.menus.push(surface);
        self.focus_keyboard();
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|s| {
            s.geometry = positioner.get_geometry();
            s.positioner = positioner;
        });
        self.place(&surface);
        surface.send_repositioned(token);
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _: Option<WlOutput>) {
        self.fullscreen_asked(&surface, true);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.fullscreen_asked(&surface, false);
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        self.retitle(&surface);
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        self.retitle(&surface);
    }
}

impl XdgDecorationHandler for State {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        // Заголовок рисует вкладка, поэтому программе свой не нужен.
        toplevel.with_pending_state(|s| s.decoration_mode = Some(Decoration::ServerSide));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
    fn request_mode(&mut self, toplevel: ToplevelSurface, _: Decoration) {
        self.new_decoration(toplevel);
    }
    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.new_decoration(toplevel);
    }
}

impl FractionalScaleHandler for State {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        with_states(&surface, |states| {
            with_fractional_scale(states, |s| s.set_preferred_scale(self.scale));
        });
    }
}

impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seats
    }
    fn cursor_image(&mut self, _: &Seat<Self>, _: CursorImageStatus) {}
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.display.get_client(s.id()).ok());
        set_data_device_focus(&self.display, seat, client);
    }
}

impl BufferHandler for State {
    fn buffer_destroyed(&mut self, _: &WlBuffer) {}
}

impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.shm
    }
}

impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf
    }

    fn dmabuf_imported(&mut self, _: &DmabufGlobal, _: Dmabuf, notifier: ImportNotifier) {
        let _ = notifier.successful::<State>();
    }
}

impl PointerConstraintsHandler for State {}

impl SelectionHandler for State {
    type SelectionUserData = ();
}

impl DataDeviceHandler for State {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.data_device
    }
}

impl DndGrabHandler for State {}
impl WaylandDndGrabHandler for State {
    fn dnd_requested<S: Source>(
        &mut self,
        source: S,
        _: Option<WlSurface>,
        seat: Seat<Self>,
        serial: Serial,
        kind: GrabType,
    ) {
        let pointer = self.pointer.clone();
        match (kind, pointer.grab_start_data()) {
            (GrabType::Pointer, Some(start)) => {
                let grab = DnDGrab::new_pointer(&self.display, start, source, seat);
                pointer.set_grab(self, grab, serial, Focus::Keep);
            }
            _ => source.cancel(),
        }
    }
}

impl OutputHandler for State {}

smithay::delegate_dispatch2!(State);

//! Мод «Виджеты»: полоска над терминалом и карточки, которые из неё раскрываются.
//!
//! Программы управляют ею обычными файлами, для этого есть команда `widget`:
//! - `$PREFIX/var/run/god-widgets/ИМЯ/КЛЮЧ` — значения, живут до закрытия приложения;
//! - `~/.config/god-termux/widgets/ИМЯ/{chip.html,card.html,style.css}` — свой вид;
//! - `~/.config/god-termux/widgets/{panel.html,panel.css}` — своя полоска целиком;
//! - `~/.config/god-termux/widgets/off` — имена скрытых виджетов.
//!
//! Поток спит на `inotify` и на таймере. Пока полоску не рисуют, он не просыпается совсем.
//! Рисует её `widget_view`.
mod meter;
mod panel;
mod storage;
use crate::{i18n::tr, java::lock, paths::paths, Shared};
use meter::Meter;
use rakit::expr::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::Relaxed},
        Mutex,
    },
    time::{Duration, Instant, SystemTime},
};

/// Имя в списке модов и в `~/.termux/builtin-mods.disabled`.
pub const MOD: &str = "widgets";
const CLOCK: &str = "clock";
/// Встроенные виджеты в порядке показа. Часы стоят отдельно, у правого края.
const BUILTIN: [&str; 5] = ["mem", "cpu", "storage", "net", CLOCK];
const TICK: Duration = Duration::from_secs(2);
/// После паузы первый замер короче, иначе полоска долго стояла бы со старыми числами.
const FIRST: Duration = Duration::from_millis(500);
/// Команда меняет несколько файлов подряд, читаются они один раз.
const SETTLE: Duration = Duration::from_millis(25);
const MAX_WIDGETS: usize = 24;
const MAX_KEYS: usize = 32;
const MAX_VALUE: u64 = 16 * 1024;
const MAX_PAGE: u64 = 256 * 1024;

pub type Values = BTreeMap<String, Value>;

/// Вырез камеры в пустой строке состояния, в точках интерфейса.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub start: f32,
    pub end: f32,
    /// Высота освободившейся строки.
    pub height: f32,
    /// Ширина экрана.
    pub width: f32,
}
impl Camera {
    /// `None` для широкой чёлки: рядом с ней значкам не хватит места.
    pub fn new(start: f32, end: f32, height: f32, width: f32) -> Option<Camera> {
        const GAP: f32 = 4.0;
        let c = Camera { start: (start - GAP).max(0.0).floor(), end: (end + GAP).min(width).ceil(), height: height.ceil(), width };
        (end > start && height > 0.0 && c.end - c.start < width * 0.3).then_some(c)
    }
    /// Камера не у края: значки стоят по обе стороны.
    fn splits(&self) -> bool {
        self.start > self.width * 0.25 && self.end < self.width * 0.75
    }
    /// `left` — что уже занято у левого края.
    pub fn css(&self, left: f32) -> String {
        let place = if self.splits() {
            // 4 точки — отступ полоски слева.
            format!(".left {{ flex: none; width: {}px; }} .camera {{ width: {}px; }} .chip {{ margin: 0 1px; padding: 0 4px; }} .pill {{ gap: 4px; padding: 0 7px; }}", (self.start - 4.0 - left).max(0.0), self.end - self.start)
        } else if self.start <= self.width * 0.25 {
            format!(".bar {{ padding-left: {}px; }}", self.end.max(left + 4.0))
        } else {
            format!(".bar {{ padding-right: {}px; }}", self.width - self.start)
        };
        format!("body, body.dark {{ --height: {}px; }} {place}", self.height)
    }
}
/// Что полоске надо обойти.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Screen {
    pub camera: Option<Camera>,
    /// Слева и справа: телефон боком, там камера или кнопки Android.
    pub sides: [f32; 2],
    /// Сколько у верхнего края отнимают закругления экрана. Карточка ниже, ей они не мешают.
    pub corners: [f32; 2],
}
/// Расстояние от верха полоски до значков.
pub const CHIP_TOP: f32 = 3.0;
impl Screen {
    /// Фон полоски идёт от края до края, отступают только значки и карточка.
    pub fn css(&self) -> String {
        let [left, right] = self.sides;
        let bar = [left.max(self.corners[0]), right.max(self.corners[1])];
        let mut css = if self.sides == [0.0; 2] { String::new() } else {
            format!(".card {{ left: {}px; right: {}px; }} ", left + 8.0, right + 8.0)
        };
        if bar != [0.0; 2] {
            css += &format!(".bar {{ padding-left: {}px; padding-right: {}px; }} ", bar[0] + 4.0, bar[1] + 4.0);
        }
        css + &self.camera.map(|c| c.css(bar[0])).unwrap_or_default()
    }
}
#[cfg(not(test))]
fn camera_now() -> &'static Mutex<Screen> {
    static CAMERA: Mutex<Screen> = Mutex::new(Screen { camera: None, sides: [0.0; 2], corners: [0.0; 2] });
    &CAMERA
}
/// Проверки идут рядом, у каждой свой экран.
#[cfg(test)]
fn camera_now() -> &'static Mutex<Screen> {
    thread_local!(static CAMERA: &'static Mutex<Screen> = Box::leak(Box::default()));
    CAMERA.with(|c| *c)
}

/// Камера есть, когда строка состояния спрятана и полоска может занять её место.
pub fn set_screen(screen: Screen) {
    if std::mem::replace(&mut *lock(camera_now()), screen) != screen {
        wake();
    }
}

/// Снимок для рисования.
#[derive(Default)]
pub struct Data {
    /// Разметка всей полоски, собранная из видов отдельных виджетов.
    pub html: String,
    /// Высота полоски в точках интерфейса.
    pub height: f32,
    /// С камерой полоска стоит на месте строки состояния.
    pub screen: Screen,
    /// Меняется, когда документ надо прочесть заново.
    pub epoch: u64,
    /// Меняется вместе со значениями.
    pub version: u64,
    pub items: Vec<(String, Values)>,
    /// Просьба из терминала: раскрыть карточку или закрыть открытую.
    pub ask: Option<Option<String>>,
    known: Vec<Known>,
}

/// Строка в настройках.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub name: String,
    pub title: String,
    pub about: &'static str,
    pub on: bool,
}

pub static DATA: Mutex<Data> = Mutex::new(Data {
    html: String::new(),
    height: 28.0,
    screen: Screen { camera: None, sides: [0.0; 2], corners: [0.0; 2] },
    epoch: 0,
    version: 0,
    items: Vec::new(),
    ask: None,
    known: Vec::new(),
});
/// Чья карточка раскрыта: для неё собираются подробности.
static OPEN: Mutex<Option<String>> = Mutex::new(None);
/// Конец трубы, который будит поток. Без него поток завершается.
static WAKE: Mutex<Option<File>> = Mutex::new(None);
/// Меняется при каждом выключении: прежний поток видит чужой номер и молчит.
static TURN: AtomicU64 = AtomicU64::new(0);
static SEEN: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
/// 2 — файл с выключенными модами ещё не читали.
#[cfg(not(test))]
static ON: AtomicU8 = AtomicU8::new(2);
// Проверки идут одновременно, полоска нужна не всем.
#[cfg(test)]
thread_local!(static LOCAL: AtomicU8 = const { AtomicU8::new(0) });

fn state<T>(f: impl FnOnce(&AtomicU8) -> T) -> T {
    #[cfg(test)]
    return LOCAL.with(f);
    #[cfg(not(test))]
    f(&ON)
}

pub fn enabled() -> bool {
    state(|on| {
        if on.load(Relaxed) == 2 {
            on.store(crate::pages::builtin_enabled(MOD) as u8, Relaxed);
        }
        on.load(Relaxed) == 1
    })
}

/// Мод включили или выключили. Сам выключатель хранит страница модов.
pub fn set_enabled(on: bool) {
    state(|v| v.store(on as u8, Relaxed));
    if !on {
        TURN.fetch_add(1, Relaxed);
        *lock(&WAKE) = None;
        *lock(&OPEN) = None;
        let mut d = lock(&DATA);
        *d = Data { epoch: d.epoch + 1, version: d.version + 1, height: d.height, ..Data::default() };
    }
}

/// Полоска нарисована: поток, если он спал, просыпается.
pub fn shown(core: &Shared) {
    SEEN.store(true, Relaxed);
    // Проверки сами кладут данные: настоящие папки им трогать нельзя.
    if !cfg!(test) {
        start(core);
    }
    if PAUSED.swap(false, Relaxed) {
        wake();
    }
}

pub fn set_open(name: Option<String>) {
    let mut open = lock(&OPEN);
    if *open != name {
        *open = name;
        drop(open);
        wake();
    }
}

pub fn known() -> Vec<Known> {
    let known = lock(&DATA).known.clone();
    if known.is_empty() { BUILTIN.map(|n| Known { name: n.into(), title: title(n).into(), about: about(n), on: true }).into() } else { known }
}

/// Прячет или возвращает виджет.
pub fn show(name: &str, on: bool) -> io::Result<()> {
    let dir = designs();
    let mut off = names_off(&dir);
    if on { off.remove(name) } else { off.insert(name.into()) };
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("off"), off.iter().map(|n| format!("{n}\n")).collect::<String>())?;
    if let Some(k) = lock(&DATA).known.iter_mut().find(|k| k.name == name) {
        k.on = on;
    }
    wake();
    Ok(())
}

fn wake() {
    if let Some(pipe) = lock(&WAKE).as_mut() {
        // Труба не ждёт: если в ней уже есть байт, поток и так проснётся.
        let _ = pipe.write(&[1]);
    }
}

/// Папка со своими видами виджетов.
pub fn designs() -> PathBuf {
    #[cfg(test)]
    if let Some(dir) = lock(&test::DESIGNS).clone() {
        return dir;
    }
    Path::new(&paths().home).join(".config/god-termux/widgets")
}

fn start(core: &Shared) {
    let mut slot = lock(&WAKE);
    if slot.is_some() {
        return;
    }
    let (live, designs) = (Path::new(paths().prefix()).join("var/run/god-widgets"), designs());
    // Значения прошлого запуска устарели вместе с программами, которые их писали.
    static CLEAN: std::sync::Once = std::sync::Once::new();
    CLEAN.call_once(|| drop(fs::remove_dir_all(&live)));
    let run = || -> io::Result<File> {
        let (rx, tx) = pipe()?;
        let worker = Worker::new(live, designs)?;
        let core = core.clone();
        std::thread::Builder::new().name("widgets".into()).spawn(move || worker.run(rx, &core))?;
        Ok(tx.into())
    };
    match run() {
        Ok(tx) => *slot = Some(tx),
        Err(e) => {
            log::error!("виджеты: {e}");
            state(|on| on.store(0, Relaxed));
        }
    }
}

fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: ядро кладёт в массив два новых дескриптора, дальше ими владеет только `OwnedFd`.
    unsafe {
        match libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) {
            0 => Ok((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

struct Worker {
    live: PathBuf,
    designs: PathBuf,
    notify: File,
    off: BTreeSet<String>,
    /// Значения, которые записали программы.
    written: BTreeMap<String, Values>,
    /// Виды из папки: разметка значка и карточки.
    own: panel::Looks,
    panel: panel::Panel,
    stamp: Vec<(PathBuf, Option<SystemTime>, u64)>,
    meter: Meter,
    /// Файлы видов изменились, документ надо прочесть заново.
    fresh: bool,
    ask: Option<Option<String>>,
    turn: u64,
}

impl Worker {
    fn new(live: PathBuf, designs: PathBuf) -> io::Result<Worker> {
        fs::create_dir_all(&live)?;
        fs::create_dir_all(&designs)?;
        // SAFETY: новый дескриптор сразу получает единственного владельца.
        let notify = unsafe {
            match libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) {
                -1 => return Err(io::Error::last_os_error()),
                fd => File::from_raw_fd(fd),
            }
        };
        panel::samples(&live.join(".default"))?;
        Ok(Worker {
            panel: panel::Panel::read(&designs),
            live,
            designs,
            notify,
            off: BTreeSet::new(),
            written: BTreeMap::new(),
            own: BTreeMap::new(),
            stamp: vec![],
            meter: Meter::default(),
            fresh: false,
            ask: None,
            turn: TURN.load(Relaxed),
        })
    }

    fn run(mut self, wake: OwnedFd, core: &Shared) {
        let mut wake = File::from(wake);
        let mut next = Instant::now() + FIRST;
        let mut wait_draw = false;
        self.read_files();
        wait_draw |= self.publish(core);
        loop {
            let paused = PAUSED.load(Relaxed);
            let wait = if paused { -1 } else { next.saturating_duration_since(Instant::now()).as_millis() as i32 + 1 };
            let mut fds = [wake.as_raw_fd(), self.notify.as_raw_fd()].map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
            // SAFETY: массив живёт дольше вызова, длина совпадает. На паузе ждём только трубу.
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), if paused { 1 } else { 2 }, wait) };
            if ready < 0 {
                continue;
            }
            if fds[0].revents != 0 {
                let mut buf = [0; 64];
                match wake.read(&mut buf) {
                    Ok(0) => return,
                    // После паузы разница за всё время сна ничего не говорит о нагрузке.
                    Ok(_) if paused => self.meter.rest(),
                    _ => {}
                }
                next = Instant::now() + if paused { FIRST } else { Duration::ZERO };
                self.read_files();
            } else if fds[1].revents != 0 {
                std::thread::sleep(SETTLE);
                self.read_files();
            }
            if Instant::now() >= next {
                // Прошлые числа так и не нарисовали: окна на экране нет.
                if wait_draw && !SEEN.load(Relaxed) {
                    PAUSED.store(true, Relaxed);
                    // Кадр мог пройти между двумя строками.
                    if !SEEN.load(Relaxed) {
                        continue;
                    }
                    PAUSED.store(false, Relaxed);
                }
                let open = lock(&OPEN).clone();
                let busy = self.meter.sample(|name| !self.off.contains(name), open.as_deref());
                next = Instant::now() + if self.meter.hurry() { FIRST } else if busy { TICK } else { to_next_minute() };
            }
            SEEN.store(false, Relaxed);
            wait_draw = self.publish(core);
        }
    }

    /// Перечитывает папки. Их немного, а число виджетов ограничено.
    fn read_files(&mut self) {
        let mut buf = [0; 4096];
        while self.notify.read(&mut buf).is_ok_and(|n| n > 0) {}
        self.watch(&self.live);
        self.watch(&self.designs);
        self.off = names_off(&self.designs);

        self.written = folders(&self.live).into_iter().map(|(name, dir)| {
            self.watch(&dir);
            (name, read_values(&dir))
        }).collect();

        let mut stamp = vec![];
        self.own.clear();
        for (name, dir) in folders(&self.designs) {
            self.watch(&dir);
            for f in fs::read_dir(&dir).into_iter().flatten().flatten().take(64) {
                let meta = f.metadata().ok();
                stamp.push((f.path(), meta.as_ref().and_then(|m| m.modified().ok()), meta.map_or(0, |m| m.len())));
            }
            let page = |file: &str| read_limited(&dir.join(file), MAX_PAGE);
            let pages = [page("chip.html"), page("card.html")];
            if pages.iter().any(Option::is_some) || dir.join("style.css").exists() {
                self.own.insert(name, pages);
            }
        }
        for f in fs::read_dir(&self.designs).into_iter().flatten().flatten().take(64) {
            let meta = f.metadata().ok().filter(|m| m.is_file() && f.file_name() != "off");
            stamp.extend(meta.map(|m| (f.path(), m.modified().ok(), m.len())));
        }
        stamp.sort();
        let old = std::mem::replace(&mut self.stamp, stamp);
        if old != self.stamp {
            self.fresh = true;
            self.panel = panel::Panel::read(&self.designs);
        }

        let ask = self.live.join(".open");
        if let Ok(name) = fs::read_to_string(&ask) {
            let _ = fs::remove_file(ask);
            let name = name.trim().to_string();
            self.ask = Some((!name.is_empty()).then_some(name));
        }
    }

    fn watch(&self, dir: &Path) {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return };
        let mask = libc::IN_CLOSE_WRITE | libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO | libc::IN_ONLYDIR;
        // SAFETY: строка живёт до конца вызова. Повторный вызов для той же папки ничего не добавляет.
        if unsafe { libc::inotify_add_watch(self.notify.as_raw_fd(), path.as_ptr(), mask) } < 0 {
            log::warn!("виджеты: {}: {}", dir.display(), io::Error::last_os_error());
        }
    }

    /// Отдаёт свежий снимок. `true`, если он отличается от прежнего.
    fn publish(&mut self, core: &Shared) -> bool {
        let changed = {
            let mut d = lock(&DATA);
            // Мод могли выключить, пока шёл замер.
            self.turn == TURN.load(Relaxed) && self.update(&mut d)
        };
        if changed {
            // Снимок уже отпущен: рисование берёт замки в обратном порядке.
            crate::lock(core).repaint();
        }
        changed
    }

    fn update(&mut self, d: &mut Data) -> bool {
        let mut names: Vec<&str> = BUILTIN.to_vec();
        let others: BTreeSet<&str> = self.written.keys().chain(self.own.keys()).map(String::as_str).collect();
        let place = names.len() - 1;
        names.splice(place..place, others.into_iter().filter(|n| !BUILTIN.contains(n)).take(MAX_WIDGETS));

        let mut items = Vec::new();
        let mut known = Vec::new();
        for name in names {
            let on = !self.off.contains(name);
            let mut v = Values::new();
            v.insert("name".into(), name.into());
            v.insert("title".into(), title(name).into());
            v.insert("label".into(), name.into());
            v.extend(self.meter.values(name));
            v.extend(self.written.get(name).cloned().unwrap_or_default());
            known.push(Known { name: name.into(), title: v["title"].to_string(), about: about(name), on });
            if on {
                finish(&mut v);
                items.push((name.to_string(), v));
            }
        }
        let shown: Vec<&str> = items.iter().map(|(n, _)| n.as_str()).collect();
        let mut screen = *lock(camera_now());
        screen.camera = screen.camera.filter(|_| self.panel.avoids_camera());
        if !self.panel.avoids_sides() {
            (screen.sides, screen.corners) = ([0.0; 2], [0.0; 2]);
        }
        let camera = screen.camera;
        let html = self.panel.page(&shown, &self.own, camera.as_ref());
        d.known = known;
        d.height = camera.map_or(self.panel.height, |c| c.height.max(self.panel.height));
        let moved = std::mem::replace(&mut d.screen, screen) != screen;
        let (fresh, ask) = (std::mem::take(&mut self.fresh) | moved | (d.html != html), self.ask.take());
        if !fresh && d.items == items && ask.is_none() {
            return false;
        }
        d.ask = ask.or(d.ask.take());
        d.epoch += fresh as u64;
        d.version += 1;
        (d.html, d.items) = (html, items);
        true
    }
}

/// Имя виджета в интерфейсе.
fn title(name: &str) -> &str {
    match name {
        "mem" => tr("Оперативная память", "Memory"),
        "cpu" => tr("Процессор", "Processor"),
        "storage" => tr("Память телефона", "Phone storage"),
        "net" => tr("Сеть", "Network"),
        CLOCK => tr("Часы", "Clock"),
        other => other,
    }
}

/// Что виджет показывает, для настроек.
fn about(name: &str) -> &'static str {
    match name {
        "mem" => tr("На что ушла память, программы терминала, подкачка", "Where memory goes, programs in the terminal, swap"),
        "cpu" => tr("Кто занимает процессор, загрузка и частота ядер", "What uses the processor, core load and frequency"),
        "storage" => tr("Сколько места занято и сколько из него занимает терминал", "How much space is used and how much of it the terminal takes"),
        "net" => tr("Скорость, сколько передано, адреса телефона", "Speed, amount transferred, phone addresses"),
        CLOCK => tr("Время, дата, календарь", "Time, date, calendar"),
        _ => tr("Добавлен из терминала", "Added from the terminal"),
    }
}

pub fn valid(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn folders(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut all: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .filter(|(name, path)| valid(name) && path.is_dir())
        .collect();
    all.sort();
    all.truncate(MAX_WIDGETS);
    all
}

fn names_off(dir: &Path) -> BTreeSet<String> {
    let text = read_limited(&dir.join("off"), MAX_VALUE).unwrap_or_default();
    text.lines().map(str::trim).filter(|n| valid(n)).map(str::to_string).collect()
}

fn read_limited(path: &Path, limit: u64) -> Option<String> {
    // Труба вместо файла остановила бы поток.
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut data = Vec::new();
    File::open(path).ok()?.take(limit).read_to_end(&mut data).ok()?;
    Some(String::from_utf8_lossy(&data).trim_end_matches(['\n', '\r']).to_string())
}

fn read_values(dir: &Path) -> Values {
    let mut files: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    files.retain(|k| valid(k));
    files.sort();
    files.truncate(MAX_KEYS);
    files.into_iter().filter_map(|k| Some((k.clone(), parse(&k, &read_limited(&dir.join(&k), MAX_VALUE)?)))).collect()
}

/// Значение ключа. Списки пишутся по строке на запись, остальное остаётся текстом или числом.
fn parse(key: &str, text: &str) -> Value {
    let pairs = |second: &str| {
        Value::list(text.lines().filter(|l| !l.trim().is_empty()).map(|l| {
            let (name, value) = l.split_once('=').unwrap_or((l, ""));
            Value::map([("name", name.trim()), (second, value.trim())])
        }))
    };
    match key {
        "rows" => pairs("value"),
        "buttons" => pairs("run"),
        "history" => bars(text.split_whitespace().filter_map(|n| n.parse().ok()).collect::<Vec<f32>>().iter(), 0.0),
        "progress" => match text.trim().trim_end_matches('%').trim_end().parse::<f64>() {
            Ok(n) if n.is_finite() => Value::Num(n.clamp(0.0, 100.0)),
            _ => Value::Null,
        },
        _ => match text.parse::<f64>() {
            // «007» и «1.50» остаются как написаны.
            Ok(n) if n.is_finite() && n.to_string() == text => Value::Num(n),
            _ => text.into(),
        },
    }
}

/// Столбики графика в процентах высоты. `full` — значение, которое займёт её всю.
fn bars<'a>(all: impl ExactSizeIterator<Item = &'a f32> + Clone, full: f32) -> Value {
    let extra = all.len().saturating_sub(meter::HISTORY);
    let all = all.skip(extra).copied();
    let top = all.clone().filter(|v| v.is_finite()).fold(full, f32::max).max(f32::MIN_POSITIVE);
    Value::list(all.map(|v| (v / top * 100.0).clamp(2.0, 100.0).round() as f64))
}

/// Разметка не умеет спрашивать, пуст ли список, и цвет не из чего взять, если его не задали.
fn finish(v: &mut Values) {
    let full = |v: &Values, key: &str| matches!(v.get(key), Some(Value::List(l)) if !l.is_empty());
    for (flag, key) in [("has_rows", "rows"), ("has_buttons", "buttons"), ("has_history", "history"), ("has_cores", "cores"), ("has_days", "days"), ("has_parts", "parts")] {
        let on = full(v, key);
        v.insert(flag.into(), on.into());
    }
    for (key, plain) in [("heading", "title"), ("value", "text")] {
        if !v.contains_key(key) {
            v.insert(key.into(), v.get(plain).cloned().unwrap_or_default());
        }
    }
    v.insert("has_progress".into(), matches!(v.get("progress"), Some(Value::Num(_))).into());
    let color = v.get("color").map(|c| c.to_string()).unwrap_or_default();
    let digits = color.strip_prefix('#').unwrap_or("");
    let ok = matches!(digits.len(), 3 | 6) && digits.bytes().all(|c| c.is_ascii_hexdigit())
        || matches!(&*color, "red" | "orange" | "yellow" | "green" | "blue" | "purple" | "pink" | "gray" | "white");
    if !ok {
        v.insert("color".into(), "var(--accent)".into());
    }
}

const CHIP: &str = include_str!("widgets/chip.html");
/// Проценты внутри полосы: так три виджета, сеть и часы помещаются на узком экране.
const PILL: &str = include_str!("widgets/pill.html");
const CARD: &str = include_str!("widgets/card.html");
pub const STYLE: &str = include_str!("widgets/style.css");

/// Ошибка в разметке, если она есть.
fn check(part: &str) -> Option<String> {
    let mut out = Vec::new();
    let text = format!("<!DOCTYPE html><html><head></head><body><div>{part}</div></body></html>");
    let read = rakit::html::parse(&text, &mut rakit::diag::Log { file: "widget".into(), out: &mut out });
    let bad = out.into_iter().find(|d| d.severity == rakit::diag::Severity::Error);
    match (read, bad) {
        (Some(_), None) => None,
        (_, bad) => Some(bad.map_or("HTML".into(), |d| d.message)),
    }
}

fn escape(text: &str) -> String {
    // Скобки `{{` в сообщении стали бы выражением.
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace("{{", "{ {")
}

fn to_next_minute() -> Duration {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    Duration::from_millis(60_050 - (now.as_millis() % 60_000) as u64)
}

/// Команда кнопки: без вкладки, в оболочке Termux. О неудаче говорит всплывающая строка.
pub fn run_hidden(command: String) {
    std::thread::spawn(move || {
        let out = crate::pages::termux_command(&["sh".into(), "-c".into(), command]).stdin(std::process::Stdio::null()).output();
        let text = match out {
            Ok(o) if o.status.success() => return,
            Ok(o) => {
                let text = String::from_utf8_lossy(&o.stderr);
                let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default().to_string();
                if last.is_empty() { trf!("Команда завершилась с кодом {}", "The command ended with code {}", o.status.code().unwrap_or(-1)) } else { last }
            }
            Err(e) => e.to_string(),
        };
        crate::jni_bridge::toast(&text);
    });
}

#[cfg(test)]
pub(crate) mod test;

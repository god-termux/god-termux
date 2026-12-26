//! Лёгкий профайлер: именованные замеры `scope("имя")` и плавающая панель с таблицей.
//! Выключен — каждый замер стоит одно чтение атомика. Включён — `Instant::now` и короткая блокировка.

use crate::i18n::tr;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{canvas, div, point, prelude::*, px, rgb, rgba, AnyElement, App, Bounds, ClickEvent, DispatchPhase, FontWeight, HitboxBehavior, Pixels, Point, TouchDragEvent, TouchPhase, Window};

static ENABLED: AtomicBool = AtomicBool::new(false);
static REG: Mutex<Option<Reg>> = Mutex::new(None);

#[derive(Clone, Copy, Default, Debug)]
struct Acc {
    cnt: u32,
    total_us: u64,
    max_us: u32,
}

struct Entry {
    name: &'static str,
    cur: Acc,
    shown: Acc,
    all_max_us: u32,
    last_us: u32,
}

struct Reg {
    entries: Vec<Entry>,
    window_start: Instant,
    shown_span: f32,
}

/// Строка таблицы за последнюю полную секунду.
#[derive(Clone, Debug)]
pub struct Row {
    pub name: &'static str,
    pub per_sec: f32,
    pub avg_ms: f32,
    pub max_ms: f32,
    pub all_max_ms: f32,
    pub total_ms_per_sec: f32,
}

/// Диагностика: значение из `~/.termux/gpui-gfx.conf` (строки `ключ=значение`).
pub fn conf(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(std::path::Path::new(crate::paths::paths().config.as_str()).join("gpui-gfx.conf")).ok()?;
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().to_string())
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Оперативная память приложения, КБ: в памяти и в подкачке.
static RAM: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Меняется при каждом включении и выключении: прежний поток видит чужой номер и выходит.
static WATCH: AtomicU64 = AtomicU64::new(0);
const RAM_EVERY: Duration = Duration::from_millis(1500);

/// Профайлер открыт: замеры, память приложения и видеопамять.
pub fn watch(on: bool) {
    reset();
    set_enabled(on);
    gpui_wgpu::WATCH_GPU_MEMORY.store(on, Ordering::Relaxed);
    let turn = WATCH.fetch_add(1, Ordering::Relaxed) + 1;
    if !on {
        return;
    }
    // Ядро обходит всю память процесса, это миллисекунды: не на главном потоке.
    let read = move || {
        while WATCH.load(Ordering::Relaxed) == turn {
            if let Some(kb) = std::fs::read_to_string("/proc/self/smaps_rollup").ok().and_then(|t| parse_rollup(&t)) {
                RAM[0].store(kb[0], Ordering::Relaxed);
                RAM[1].store(kb[1], Ordering::Relaxed);
            }
            std::thread::sleep(RAM_EVERY);
        }
    };
    if let Err(e) = std::thread::Builder::new().name("prof-ram".into()).spawn(read) {
        log::warn!("замер памяти не запущен: {e}");
    }
}

pub(crate) fn parse_rollup(text: &str) -> Option<[u64; 2]> {
    let kb = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.split_whitespace().next()?.parse().ok());
    Some([kb("Pss:")?, kb("SwapPss:").unwrap_or(0)])
}

/// МБ: память, подкачка, текстуры и буферы, кадры экрана.
fn memory() -> [u64; 4] {
    let mb = |v: &AtomicU64, unit: u64| (v.load(Ordering::Relaxed) + unit / 2) / unit;
    [mb(&RAM[0], 1 << 10), mb(&RAM[1], 1 << 10), mb(&gpui_wgpu::GPU_MEMORY[0], 1 << 20), mb(&gpui_wgpu::GPU_MEMORY[1], 1 << 20)]
}

pub fn reset() {
    if let Ok(mut g) = REG.lock() {
        *g = None;
    }
}

/// Охранник замера: время считается до `drop`.
pub struct Scope {
    name: &'static str,
    t0: Option<Instant>,
}

#[inline]
pub fn scope(name: &'static str) -> Scope {
    Scope {
        name,
        t0: if ENABLED.load(Ordering::Relaxed) { Some(Instant::now()) } else { None },
    }
}

impl Drop for Scope {
    #[inline]
    fn drop(&mut self) {
        if let Some(t0) = self.t0 {
            record(self.name, t0.elapsed());
        }
    }
}

/// Добавляет готовый замер (для накопления внутри цикла).
pub fn record(name: &'static str, d: Duration) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let us = d.as_micros().min(u32::MAX as u128) as u32;
    let Ok(mut g) = REG.lock() else { return };
    let reg = g.get_or_insert_with(|| Reg { entries: Vec::new(), window_start: Instant::now(), shown_span: 1.0 });
    let e = match reg.entries.iter().position(|e| e.name == name) {
        Some(i) => &mut reg.entries[i],
        None => {
            reg.entries.push(Entry { name, cur: Acc::default(), shown: Acc::default(), all_max_us: 0, last_us: 0 });
            reg.entries.last_mut().unwrap()
        }
    };
    e.cur.cnt += 1;
    e.cur.total_us += us as u64;
    e.cur.max_us = e.cur.max_us.max(us);
    e.all_max_us = e.all_max_us.max(us);
    e.last_us = us;
}

/// Показатели за последнюю полную секунду; сверху замеры с самым большим пиком за всё время.
pub fn snapshot() -> Vec<Row> {
    let Ok(mut g) = REG.lock() else { return Vec::new() };
    let Some(reg) = g.as_mut() else { return Vec::new() };
    let span = reg.window_start.elapsed().as_secs_f32();
    if span >= 1.0 {
        for e in &mut reg.entries {
            e.shown = e.cur;
            e.cur = Acc::default();
        }
        reg.shown_span = span;
        reg.window_start = Instant::now();
    }
    let span = reg.shown_span.max(0.1);
    let mut rows: Vec<Row> = reg
        .entries
        .iter()
        .filter(|e| e.shown.cnt > 0)
        .map(|e| Row {
            name: e.name,
            per_sec: e.shown.cnt as f32 / span,
            avg_ms: e.shown.total_us as f32 / e.shown.cnt as f32 / 1000.0,
            max_ms: e.shown.max_us as f32 / 1000.0,
            all_max_ms: e.all_max_us as f32 / 1000.0,
            total_ms_per_sec: e.shown.total_us as f32 / 1000.0 / span,
        })
        .collect();
    rows.sort_by(|a, b| b.all_max_ms.total_cmp(&a.all_max_ms));
    rows
}

/// Имена замеров русские, их записывают в разных местах.
fn tr_name(name: &str) -> String {
    let pairs = [("(всё)", "(all)"), ("в движении", "moving"), ("ввод→кадр", "input→frame")];
    if !crate::i18n::english() {
        return name.into();
    }
    pairs.iter().fold(name.into(), |name: String, (ru, en)| name.replace(ru, en))
}

/// Форматирует строку таблицы моноширинными колонками.
pub fn format_row(r: &Row) -> String {
    format!(
        "{:<17}{:>6.1}{:>7.2}{:>7.1}{:>7.1}",
        tr_name(r.name).chars().take(17).collect::<String>(),
        r.per_sec,
        r.avg_ms,
        r.max_ms,
        r.all_max_ms
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProfCmd {
    Reset,
    TogglePause,
    /// Развернуть подробности или оставить только строку с памятью.
    ToggleOpen,
    ToggleSync,
    Close,
}

pub type ProfSink = Rc<dyn Fn(ProfCmd, &mut Window, &mut App)>;

/// Где стоит окошко. Меняется прямо во время жеста, поэтому ячейки, а не поля окна.
#[derive(Default)]
pub struct Float {
    /// Куда его поставили пальцем. Пусто — правый верхний угол.
    pos: Cell<Option<Point<Pixels>>>,
    /// Где оно нарисовано на самом деле: край экрана и клавиатура его сдвигают.
    pub shown: Cell<Bounds<Pixels>>,
    /// Палец на окошке: отступ от его угла и сдвинулся ли палец с места.
    grab: Cell<Option<(Point<Pixels>, bool)>>,
}

pub struct View<'a> {
    pub rows: &'a [Row],
    pub paused: bool,
    pub open: bool,
    pub sync: bool,
    /// Часть экрана, за которую окошко не выходит.
    pub area: Bounds<Pixels>,
    pub float: Rc<Float>,
}

/// Сдвиг, после которого касание считается перетаскиванием.
const SLOP: f32 = 8.0;
const GAP: Pixels = px(6.0);

impl Float {
    fn place(&self, area: Bounds<Pixels>, width: Pixels) -> Point<Pixels> {
        let far = area.bottom_right() - point(width, self.shown.get().size.height);
        let at = self.pos.get().unwrap_or(point(far.x - GAP, area.origin.y + px(30.0)));
        point(at.x.min(far.x).max(area.origin.x), at.y.min(far.y).max(area.origin.y))
    }

    /// `true` — это было касание, а не перетаскивание.
    fn drag(&self, ev: &TouchDragEvent) -> bool {
        let Some((off, moved)) = self.grab.get() else { return false };
        match ev.phase {
            TouchPhase::Started => {}
            TouchPhase::Moved => {
                let d = ev.position - ev.start_position;
                if moved || d.x.as_f32().hypot(d.y.as_f32()) > SLOP {
                    self.grab.set(Some((off, true)));
                    self.pos.set(Some(ev.position - off));
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.grab.set(None);
                return !moved && ev.phase == TouchPhase::Ended;
            }
        }
        false
    }
}

/// Прозрачный слой поверх шапки: ведёт окошко за пальцем, а касание разворачивает его.
fn handle(float: Rc<Float>, on: ProfSink) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if ev.phase == TouchPhase::Started {
                    if window.default_prevented() || !hitbox.is_hovered(window) {
                        return;
                    }
                    window.prevent_default();
                    float.grab.set(Some((ev.start_position - float.shown.get().origin, false)));
                } else if float.grab.get().is_none() {
                    return;
                }
                cx.stop_propagation();
                if float.drag(ev) {
                    on(ProfCmd::ToggleOpen, window, cx);
                }
                window.refresh();
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Плавающее окошко: кадры, оперативная и видеопамять, по касанию — таблица замеров.
pub fn render_panel(v: View, on: ProfSink) -> AnyElement {
    let _p = scope("ui.profiler");
    let row = |name: &str| v.rows.iter().find(|r| r.name == name);
    let (fps, worst) = row("gpui.frame(всё)").map_or((0.0, 0.0), |r| (r.per_sec, r.max_ms));
    let width = if v.open { px(330.0).min(v.area.size.width) } else { px(176.0) };
    let at = v.float.place(v.area, width);
    let [ram, swap, textures, frames] = memory();
    let dim = |text: String| div().text_color(rgb(0x9aa0aa)).child(text);
    let number = |name: &'static str, mb: u64| {
        div().flex().gap(px(4.0)).child(dim(name.into())).child(div().text_color(rgb(0xffffff)).child(trf!("{mb} МБ", "{mb} MB")))
    };
    let btn = |id: &'static str, text: &'static str, cmd: ProfCmd| {
        let on = on.clone();
        div()
            .id(id)
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(rgba(0xffffff22))
            .text_color(rgb(0xffffff))
            .active(|s| s.opacity(0.6))
            .on_click(move |_: &ClickEvent, w, cx| on(cmd, w, cx))
            .child(text)
    };
    let float = v.float.clone();
    let mut panel = div()
        .absolute()
        .left(at.x)
        .top(at.y)
        .w(width)
        .p(px(8.0))
        .rounded(px(12.0))
        .bg(rgba(0x0b0c0fe6))
        .border_1()
        .border_color(rgba(0xffffff33))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .occlude()
        .font_family("Droid Sans Mono")
        .text_size(px(11.0))
        .child(
            canvas(
                move |bounds, window, _| {
                    // Высота известна только после раскладки: если окошко выросло за край, нужен ещё кадр.
                    if float.shown.replace(bounds).size != bounds.size {
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            // Отступы считаются от внутреннего края рамки, а нужен внешний.
            .absolute()
            .top(px(-1.0))
            .bottom(px(-1.0))
            .left(px(-1.0))
            .right(px(-1.0)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(if worst <= 17.0 { 0x80f4d0 } else if worst <= 34.0 { 0xf4d080 } else { 0xf48080 }))
                                .child(if fps > 0.0 { trf!("{fps:.0} FPS · макс {worst:.0} мс", "{fps:.0} FPS · max {worst:.0} ms") } else { tr("экран не меняется", "the screen is still").into() }),
                        )
                        .child(number("RAM", ram + swap))
                        .child(number("VRAM", textures + frames))
                        .child(handle(v.float.clone(), on.clone())),
                )
                .child(
                    btn("prof-close", "×", ProfCmd::Close)
                        .size(px(40.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(18.0)),
                ),
        );
    if v.open {
        let mut table = div()
            .id("prof-scroll")
            .max_h(px(260.0).min(v.area.size.height * 0.4))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .text_size(px(10.0))
            .child(dim(format!("{:<17}{:>6}{:>7}{:>7}{:>7}", tr("замер (по пику)", "metric (by peak)"), tr("/с", "/s"), tr("ср,мс", "avg,ms"), tr("макс1с", "max1s"), tr("ПИК", "PEAK"))));
        for r in v.rows.iter().take(40) {
            let hot = r.max_ms > 16.0;
            table = table.child(div().text_color(rgb(if hot { 0xffc266 } else { 0xedeef0 })).child(format_row(r)));
        }
        if v.rows.is_empty() {
            table = table.child(dim(tr("ждём данные…", "waiting for data…").into()));
        }
        panel = panel
            .child(
                div()
                    .text_size(px(10.0))
                    .child(dim(trf!("RAM: в памяти {ram}, в подкачке {swap}", "RAM: in memory {ram}, in swap {swap}")))
                    .child(dim(trf!("VRAM: текстуры и буферы {textures}, кадры экрана {frames}", "VRAM: textures and buffers {textures}, screen frames {frames}")))
                    .children(row("lat.ввод→кадр").map(|l| dim(trf!("ввод→кадр: {:.0} мс, пик {:.0}", "input→frame: {:.0} ms, peak {:.0}", l.avg_ms, l.all_max_ms)))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(btn("prof-pause", if v.paused { tr("Пуск", "Start") } else { tr("Пауза", "Pause") }, ProfCmd::TogglePause))
                    .child(btn("prof-reset", tr("Сброс", "Reset"), ProfCmd::Reset))
                    .child(btn("prof-sync", if v.sync { tr("GPU-синхр: вкл", "GPU sync: on") } else { tr("GPU-синхр", "GPU sync") }, ProfCmd::ToggleSync)),
            )
            .child(table);
    }
    panel.into_any_element()
}

/// Профайлер один на процесс: тесты, которые его включают, идут по очереди.
#[cfg(test)]
pub static ONE_TEST: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn window_follows_the_finger_and_stays_on_screen() {
        let at = |x: f32, y: f32| point(px(x), px(y));
        let area = Bounds { origin: at(0., 30.), size: gpui::size(px(400.), px(700.)) };
        let f = Float::default();
        let shown = |f: &Float| {
            let origin = f.place(area, px(176.));
            f.shown.set(Bounds { origin, size: gpui::size(px(176.), px(60.)) });
            origin
        };
        shown(&f);
        assert_eq!(shown(&f), at(218., 60.));
        let touch = |f: &Float, phase, x: f32, y: f32| {
            f.drag(&TouchDragEvent { phase, start_position: at(230., 70.), position: at(x, y) })
        };
        let grab = |f: &Float| f.grab.set(Some((at(230., 70.) - f.shown.get().origin, false)));
        // Дрожание пальца — всё ещё касание.
        grab(&f);
        assert!(!touch(&f, TouchPhase::Moved, 233., 72.) && touch(&f, TouchPhase::Ended, 233., 72.));
        assert_eq!(shown(&f), at(218., 60.));
        // Перетаскивание сохраняет место захвата и не разворачивает окошко.
        grab(&f);
        assert!(!touch(&f, TouchPhase::Moved, 100., 300.));
        assert_eq!(shown(&f), at(88., 290.));
        assert!(!touch(&f, TouchPhase::Moved, -500., 5000.) && !touch(&f, TouchPhase::Ended, -500., 5000.));
        assert_eq!(shown(&f), at(0., 670.));
        assert!(!touch(&f, TouchPhase::Moved, 50., 50.), "без захвата окошко стоит");
        assert_eq!(shown(&f), at(0., 670.));
    }

    #[::core::prelude::v1::test]
    fn reads_own_memory() {
        let text = "0-1 ---p 0 00:00 0 [rollup]\nRss:  900 kB\nPss:   700 kB\nPss_Dirty: 5 kB\nSwap: 90 kB\nSwapPss: 80 kB\n";
        assert_eq!(parse_rollup(text), Some([700, 80]));
        let own = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap();
        assert!(parse_rollup(&own).unwrap()[0] > 1000);
    }

    #[::core::prelude::v1::test]
    fn records_only_when_enabled_and_sorts_by_total() {
        let _one = ONE_TEST.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        set_enabled(false);
        record("off", Duration::from_millis(5));
        assert!(snapshot().is_empty());
        set_enabled(true);
        record("small", Duration::from_micros(100));
        for _ in 0..3 {
            record("big", Duration::from_millis(4));
        }
        std::thread::sleep(Duration::from_millis(1050));
        // Параллельные тесты тоже пишут замеры (vt.feed и т.п.): смотрим только свои имена.
        let rows: Vec<Row> = snapshot().into_iter().filter(|r| r.name == "big" || r.name == "small").collect();
        set_enabled(false);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "big");
        assert!((rows[0].avg_ms - 4.0).abs() < 0.1);
        assert!((rows[0].max_ms - 4.0).abs() < 0.1);
        assert!(format_row(&rows[0]).starts_with("big"));
        reset();
    }
}

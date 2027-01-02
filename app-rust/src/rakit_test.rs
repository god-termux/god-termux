//! Страница на HTML без телефона: рисует настоящий рендерер GPUI, но в память.
use super::*;
use gpui::{
    point, Bounds, DevicePixels, NoopTextSystem, PlatformAtlas, PlatformHeadlessRenderer, PlatformInput, Scene, Size,
    TouchEvent, TouchId, TouchPhase::{self, *},
};
use std::cell::{Cell, RefCell};

pub(crate) type Gpu = Rc<RefCell<gpui_wgpu::WgpuHeadlessRenderer>>;

/// Отдаёт окну общий рендерер, чтобы тест мог снять кадр сам.
pub(crate) struct Lent(pub Gpu);
impl PlatformHeadlessRenderer for Lent {
    fn render_scene_to_image(&mut self, s: &Scene, size: Size<DevicePixels>) -> gpui::Result<gpui::BgraImage> {
        self.0.borrow_mut().render_scene_to_image(s, size)
    }
    fn render_scene(&mut self, s: &Scene, size: Size<DevicePixels>) -> gpui::Result<()> {
        self.0.borrow_mut().render_scene(s, size)
    }
    fn sprite_atlas(&self) -> Rc<dyn PlatformAtlas> {
        self.0.borrow().sprite_atlas()
    }
}

thread_local! {
    static TASKS: RefCell<Option<Box<dyn Fn() -> bool>>> = const { RefCell::new(None) };
}
/// Платформа для окна без экрана. Её задачи запускает `run_tasks`.
pub(crate) fn offscreen(gpu: Option<Gpu>, text: Arc<dyn gpui::PlatformTextSystem>) -> Rc<platform_wrap::TerminalPlatform> {
    let renderer = gpu.map(|gpu| -> gpui::HeadlessRendererFactory { Box::new(move || Ok(Some(Box::new(Lent(gpu.clone())) as _))) });
    let (platform, run) = gpui::bench_platform(renderer, text).into_parts();
    TASKS.set(Some(Box::new(run)));
    platform_wrap::TerminalPlatform::wrap(platform)
}
pub(crate) fn run_tasks() -> bool {
    TASKS.with_borrow(|run| run.as_ref().is_some_and(|run| run()))
}
/// Снимок кадра в привычном RGBA.
pub(crate) fn snapshot(gpu: &Gpu, scene: &Scene, size: Size<DevicePixels>) -> image::RgbaImage {
    let picture = gpu.borrow_mut().render_scene_to_image(scene, size).unwrap();
    let (w, h) = (picture.size().width.0 as u32, picture.size().height.0 as u32);
    let mut pixels = picture.into_bytes();
    pixels.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    image::RgbaImage::from_raw(w, h, pixels).unwrap()
}

struct Screen<'a> {
    w: &'a mut Window,
    cx: &'a mut App,
    gpu: Gpu,
    core: Shared,
}
impl Screen<'_> {
    fn draw(&mut self) {
        self.w.refresh();
        self.w.draw(self.cx);
    }
    fn touch(&mut self, phase: TouchPhase, x: f32, y: f32) {
        let e = TouchEvent { id: TouchId(1), phase, position: point(px(x), px(y)), ..Default::default() };
        self.w.dispatch_event(PlatformInput::Touch(e), self.cx);
        self.draw();
    }
    /// Середина элемента в окне.
    fn middle(&self, selector: &str) -> (f32, f32) {
        rakit_page::probe(|ui, d, at| {
            let e = ui.query(d, selector).unwrap_or_else(|| panic!("нет {selector}"));
            let r = ui.bounds(e).unwrap();
            (at.x.as_f32() + r.x + r.w / 2., at.y.as_f32() + r.y + r.h / 2.)
        })
    }
    fn tap(&mut self, selector: &str) {
        let (x, y) = self.middle(selector);
        self.touch(Started, x, y);
        self.touch(Ended, x, y);
    }
    /// Кадры в темпе экрана: `n` штук по 1/120 с.
    fn wait(&mut self, n: usize) {
        for _ in 0..n {
            std::thread::sleep(Duration::from_micros(8333));
            self.draw();
        }
    }
    /// Ведёт палец `n` кадров по `(dx, dy)` за кадр.
    fn drag(&mut self, from: (f32, f32), step: (f32, f32), n: usize) -> (f32, f32) {
        self.touch(Started, from.0, from.1);
        let mut at = from;
        for _ in 0..n {
            std::thread::sleep(Duration::from_micros(8333));
            at = (at.0 + step.0, at.1 + step.1);
            self.touch(Moved, at.0, at.1);
        }
        at
    }
    fn scroll(&self, selector: &str) -> (f32, f32) {
        rakit_page::probe(|ui, d, _| ui.scroll(ui.query(d, selector).unwrap()).unwrap())
    }
    fn set_scroll(&mut self, selector: &str, x: f32, y: f32) {
        rakit_page::probe(|ui, d, _| ui.set_scroll(ui.query(d, selector).unwrap(), x, y));
        self.draw();
    }
    /// Сколько команд отдали кнопки страницы.
    fn opened(&mut self) -> usize {
        self.draw();
        rakit_page::ORDERS.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn picture(&mut self) -> image::RgbaImage {
        let k = self.w.scale_factor();
        let size = self.w.viewport_size().map(|v| DevicePixels((v.as_f32() * k).round() as i32));
        snapshot(&self.gpu, self.w.rendered_scene(), size)
    }
}

/// Открывает страницу в окне без экрана. Размер в точках, масштаб окна 2.
fn page(html: Option<(String, String)>, w: f32, h: f32, f: impl FnOnce(&mut Screen) + 'static) {
    page_then(html, w, h, f, |_, _| {});
}

type After = Box<dyn FnOnce()>;
thread_local! {
    static AFTER: RefCell<Option<After>> = const { RefCell::new(None) };
}
pub(crate) fn later(f: impl FnOnce() + 'static) {
    AFTER.with(|a| *a.borrow_mut() = Some(Box::new(f)));
}
/// Приложение запущено и свободно: здесь работают задачи и таймеры GPUI.
pub fn after_launch() {
    if let Some(f) = AFTER.with(|a| a.borrow_mut().take()) {
        f();
    }
}

fn page_then(
    html: Option<(String, String)>, w: f32, h: f32, f: impl FnOnce(&mut Screen) + 'static,
    after: impl FnOnce(gpui::AnyWindowHandle, gpui::AsyncApp) + 'static,
) {
    // Очередь клавиш в приложении общая, поэтому страницы проверяются по одной.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut sessions = SessionManager::new();
    let sid = sessions.add_session(24, 80, 100).unwrap();
    let bounds = Arc::new(Mutex::new(SplitRect::new(0., 0., 360., 640.)));
    let core = split_test::test_core(sessions, PaneManager::new(sid), bounds);
    lock(&core).pages.kind = Some(pages::PageKind::Rakit);
    rakit_page::open(html);
    let gpu: Gpu = Rc::new(RefCell::new(gpui_wgpu::WgpuHeadlessRenderer::new().unwrap()));
    let platform = offscreen(Some(gpu.clone()), Arc::new(NoopTextSystem));
    Application::with_platform(platform).run(move |cx| {
        let model = core.clone();
        let area = Bounds { origin: point(px(0.), px(0.)), size: gpui::size(px(w), px(h)) };
        let options = WindowOptions { window_bounds: Some(gpui::WindowBounds::Windowed(area)), ..Default::default() };
        let window: gpui::AnyWindowHandle = cx.open_window_now(options, move |_, cx| cx.new(|_| Root::new(model))).unwrap().into();
        window
            .update(cx, |view, w, cx| {
                let root = view.downcast::<Root>().ok().unwrap();
                root.update(cx, |r, _| r.sync_route());
                f(&mut Screen { w, cx, gpu, core });
            })
            .unwrap();
        let app = cx.to_async();
        later(move || after(window, app));
    });
}

/// Бесконечная анимация идёт по таймеру: 60 кадров в секунду, а когда её не
/// видно, 10. Таймеры здесь настоящие.
#[test]
fn endless_animation_wakes_by_timer() {
    let count = |style: &str| {
        let html = "<!DOCTYPE html><html><head><link rel='stylesheet' href='s.css'></head><body><div id='a'></div></body></html>";
        let css = format!("body{{margin:0;height:100vh}} #a{{width:40px;height:40px;background-color:#f00;animation:x 1s linear infinite;{style}}} @keyframes x{{to{{transform:rotate(360deg)}}}}");
        let seen = Rc::new(Cell::new(0));
        let out = seen.clone();
        let draw = |w: &mut Window, cx: &mut App| {
            w.refresh();
            w.draw(cx);
        };
        page_then(Some((html.into(), css)), 393., 851., |s| (0..20).for_each(|_| s.draw()), move |window, mut cx| {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(1) {
                run_tasks();
                if rakit_page::awake() {
                    window.update(&mut cx, |_, w, cx| draw(w, cx)).unwrap();
                    seen.set(seen.get() + 1);
                }
                std::thread::sleep(Duration::from_millis(4));
            }
        });
        out.get()
    };
    let (seen, hidden) = (count(""), count("margin-top:5000px"));
    println!("видимая {seen}, скрытая {hidden} кадров за секунду");
    assert!((25..=84).contains(&seen), "{seen}");
    // Первые 10 кадров страница ещё смотрит, меняется ли что-нибудь.
    assert!((4..=24).contains(&hidden), "{hidden}");
}

#[test]
fn html_page_draws_and_takes_input() {
    page(None, 393., 851., |s| {
        let core = s.core.clone();
        let t = Instant::now();
        s.draw();
        println!("первый кадр {} мс", t.elapsed().as_millis());
        assert_eq!(rakit_page::probe(|ui, _, _| ui.stats().laid), 1, "страница открывается за одну раскладку");
        let t = Instant::now();
        for _ in 0..20 {
            s.draw();
        }
        println!("следующие по {:.1} мс", t.elapsed().as_secs_f32() * 50.);

        // Кадр видеокарты против рисования на процессоре.
        let shot = s.picture();
        let k = s.w.scale_factor();
        let (plain, at) = rakit_page::probe(|ui, _, at| (ui.snapshot(&mut Default::default()).unwrap(), at));
        let (ox, oy) = ((at.x.as_f32() * k).round() as u32, (at.y.as_f32() * k).round() as u32);
        let (mut sum, mut far, mut n) = (0u64, 0u32, 0u32);
        for y in 0..plain.height().min(shot.height() - oy) {
            for x in 0..plain.width().min(shot.width() - ox) {
                let a = shot.get_pixel(ox + x, oy + y).0;
                let b = plain.pixel(x, y).unwrap();
                for (a, b) in [(a[0], b.red()), (a[1], b.green()), (a[2], b.blue())] {
                    let d = a.abs_diff(b);
                    sum += u64::from(d);
                    far += u32::from(d > 48);
                    n += 1;
                }
            }
        }
        let mean = sum as f32 / n as f32;
        println!("масштаб {k}, кадр {:?}, в среднем {mean:.3}, далёких {far} из {n}", shot.dimensions());
        if let Ok(dir) = std::env::var("SAVE") {
            // PPM: у крейта image здесь нет кодировщиков.
            let mut out = format!("P6 {} {} 255\n", shot.width(), shot.height()).into_bytes();
            out.extend(shot.pixels().flat_map(|p| [p.0[0], p.0[1], p.0[2]]));
            std::fs::write(format!("{dir}/gpu.ppm"), out).unwrap();
        }
        assert!(n > 100_000 && mean < 1.0 && far < n / 200);

        // Поле: касание ставит фокус, клавиатура печатает и стирает.
        s.tap("#name");
        assert!(rakit_page::probe(|ui, _, _| ui.focused_field().is_some()));
        rakit_page::probe(|ui, _, _| ui.key(rakit::input::Key::SelectAll));
        lock(&core).ime_event(ImeEvent::Direct("dateх\u{8}".into()));
        s.draw();
        assert_eq!(rakit_page::probe(|ui, _, _| ui.get("app", "command")).unwrap().to_string(), "date");
        assert!(lock(&core).hardware_key(&keys::Key { code: 21, ..Default::default() }));
        assert!(lock(&core).hardware_key(&keys::Key { unicode: 'X' as i32, shift: true, ..Default::default() }));
        s.draw();
        assert_eq!(rakit_page::probe(|ui, _, _| ui.get("app", "command")).unwrap().to_string(), "datXe");
        // То же поле со своей клавиатурой: она встаёт под страницей и прячется вместе с фокусом.
        {
            let root = s.w.root::<Root>().flatten().unwrap();
            root.update(s.cx, |r, _| r.own_keyboard = true);
        }
        let tall = s.w.viewport_size().height.as_f32();
        s.tap("#name");
        s.draw();
        assert!(softkeys::shown());
        for key in ["End", "стереть", "пробел"] {
            let position = softkeys::spot(key);
            assert!(position.y.as_f32() > tall - softkeys::height(false));
            for phase in [Started, Ended] {
                assert!(softkeys::touch(&TouchEvent { id: TouchId(9), phase, position, ..Default::default() }));
            }
            s.draw();
        }
        assert_eq!(rakit_page::probe(|ui, _, _| ui.get("app", "command")).unwrap().to_string(), "datX ");
        {
            let root = s.w.root::<Root>().flatten().unwrap();
            root.update(s.cx, |r, cx| { r.handle_page(pages::PageCmd::Blur, cx); r.own_keyboard = false });
        }
        s.draw();
        assert!(!softkeys::shown());

        // Ползунок идёт за пальцем и не прокручивает страницу.
        let (x, y) = s.middle("#level");
        s.touch(Started, x, y);
        s.touch(Moved, x + 40., y);
        s.touch(Ended, x + 40., y);
        let level = rakit_page::probe(|ui, _, _| ui.get("app", "level")).unwrap().to_string();
        assert!(level.parse::<f32>().unwrap() > 60., "{level}");

        // Протяжка прокручивает и ничего не нажимает.
        let top = |_: &mut Screen| rakit_page::probe(|ui, d, _| ui.scroll(ui.query(d, "body").unwrap()).unwrap().1);
        let (x, y) = s.middle(".grid button");
        s.touch(Started, x, y);
        for i in 1..8 {
            s.touch(Moved, x, y - 20. * i as f32);
        }
        s.touch(Ended, x, y - 140.);
        assert!(top(s) > 60., "{}", top(s));
        assert_eq!(lock(&core).pages.kind, Some(pages::PageKind::Rakit));
    });
}

/// Длинная страница: 300 строк с тенью, картинкой из градиента и кнопкой.
fn long_page() -> (String, String) {
    let rows: String = (0..300)
        .map(|i| format!("<div class='r'><i></i><b>Строка {i}</b><span>подпись номер {}</span><button data-on-click=\"run('x')\">Да</button></div>", i * 7))
        .collect();
    let css = "body{margin:0;height:100vh;overflow-y:auto;font-family:sans-serif;font-size:16px;background-color:#101216;color:#eee}
        .all{margin:12px;border-radius:18px;background-color:#1a1d23;border:1px solid #333;box-shadow:0 4px 12px #0008}
        .r{display:flex;align-items:center;gap:10px;margin:10px;padding:12px;border-radius:14px;background-color:#23262d;box-shadow:0 2px 6px #0006}
        i{width:36px;height:36px;border-radius:10px;background-image:linear-gradient(135deg,#2f6bff,#ff5c8a)} span{flex-grow:1;color:#9aa}
        button{padding:8px 14px;border:none;border-radius:10px;background-color:#7aa7ff}";
    let head = "<!DOCTYPE html><html><head><link rel='stylesheet' href='s.css'></head>";
    (format!("{head}<body><div class='all'>{rows}</div></body></html>"), css.into())
}

#[test]
fn swipes_behave_like_android() {
    page(None, 393., 700., |s| {
        s.wait(2);
        let start = s.opened();
        let mut bad = Vec::new();
        let mut check = |ok: bool, what: String| {
            println!("{} {what}", if ok { "  да" } else { " НЕТ" });
            if !ok {
                bad.push(what);
            }
        };
        let button = s.middle(".grid button");

        // Бросок с кнопки: едет дальше сам, замедляется и ничего не нажимает.
        let at = s.drag(button, (0., -12.), 10);
        s.touch(Ended, at.0, at.1);
        let lift = s.scroll("body").1;
        let mut path = vec![lift];
        for _ in 0..40 {
            s.wait(1);
            path.push(s.scroll("body").1);
        }
        check(path[5] > lift + 5., format!("после броска страница едет дальше: {lift:.0} → {:.0}", path[40]));
        check(path.windows(2).all(|p| p[1] >= p[0]), "инерция не дёргается назад".into());
        check(s.opened() == start, "бросок с кнопки её не нажимает".into());

        // Медленная протяжка с остановкой: инерции нет.
        s.set_scroll("body", 0., 0.);
        let at = s.drag(button, (0., -6.), 12);
        for _ in 0..20 {
            std::thread::sleep(Duration::from_micros(8333));
            s.touch(Moved, at.0, at.1);
        }
        let before = s.scroll("body").1;
        s.touch(Ended, at.0, at.1);
        s.wait(10);
        check((s.scroll("body").1 - before).abs() < 1., format!("палец остановился, страница тоже: {before:.1} → {:.1}", s.scroll("body").1));

        // Начало протяжки: без скачка на величину порога.
        s.set_scroll("body", 0., 0.);
        s.touch(Started, button.0, button.1);
        let (mut last, mut jump) = (0f32, 0f32);
        for i in 1..=20 {
            s.touch(Moved, button.0, button.1 - 2. * i as f32);
            let y = s.scroll("body").1;
            (jump, last) = (jump.max(y - last), y);
        }
        s.touch(Ended, button.0, button.1 - 40.);
        check(jump <= 4., format!("начало протяжки плавное: наибольший шаг {jump:.1} при шаге пальца 2"));

        // Касание останавливает инерцию и не жмёт то, что оказалось под пальцем.
        s.set_scroll("body", 0., 0.);
        s.wait(5);
        let at = s.drag((200., 600.), (0., -8.), 8);
        s.touch(Ended, at.0, at.1);
        let flying = s.scroll("body").1;
        s.wait(2);
        let moving = s.scroll("body").1 > flying;
        let b = s.middle(".grid button");
        s.touch(Started, b.0, b.1);
        let caught = s.scroll("body").1;
        s.wait(4);
        s.touch(Ended, b.0, b.1);
        s.wait(4);
        check(moving && (s.scroll("body").1 - caught).abs() < 1., "касание ловит летящую страницу".into());
        let now = s.opened();
        check(now == start, format!("касание во время полёта ничего не нажимает (команд {start} → {now})"));

        // Система отобрала жест: ни щелчка, ни полёта.
        s.set_scroll("body", 0., 0.);
        s.wait(5);
        let at = s.drag(button, (0., -12.), 8);
        s.touch(Cancelled, at.0, at.1);
        let y = s.scroll("body").1;
        s.wait(10);
        check((s.scroll("body").1 - y).abs() < 1., format!("отменённый жест не запускает полёт: {y:.0} → {:.0}", s.scroll("body").1));

        // Упор в начало и в конец.
        s.set_scroll("body", 0., 0.);
        let at = s.drag((200., 300.), (0., 20.), 10);
        s.touch(Ended, at.0, at.1);
        s.wait(10);
        check(s.scroll("body").1 == 0., "вверх дальше начала не уезжает".into());
        s.set_scroll("body", 0., 99999.);
        let end = s.scroll("body").1;
        let at = s.drag((200., 500.), (0., -20.), 10);
        s.touch(Ended, at.0, at.1);
        s.wait(30);
        check(s.scroll("body").1 == end && !rakit_page::probe(|ui, _, _| ui.animating() && ui.stats().layouts > 0), format!("вниз дальше конца ({end:.0}) не уезжает"));

        // Полоса ярлыков листается вбок и не тащит страницу.
        s.set_scroll("body", 0., 300.);
        let strip = s.middle(".strip");
        let y = s.scroll("body").1;
        let at = s.drag(strip, (-9., -1.), 10);
        s.touch(Ended, at.0, at.1);
        s.wait(10);
        let x = s.scroll(".strip").0;
        check(x > 30. && (s.scroll("body").1 - y).abs() < 1., format!("свайп вбок листает только полосу: {x:.0}"));
        // Почти вертикальный свайп по той же полосе листает страницу.
        s.set_scroll(".strip", 40., 0.);
        let y = s.scroll("body").1;
        let at = s.drag(strip, (-1., 10.), 10);
        s.touch(Ended, at.0, at.1);
        s.wait(3);
        check((s.scroll(".strip").0 - 40.).abs() < 0.1 && s.scroll("body").1 < y - 40., format!("свайп вниз по полосе листает страницу: {y:.0} → {:.0}, полоса {:.0}", s.scroll("body").1, s.scroll(".strip").0));

        // Обычное нажатие после всего этого работает.
        s.wait(120);
        s.set_scroll("body", 0., 0.);
        s.tap(".grid button");
        let now = s.opened();
        check(now == start + 1, format!("нажатие на кнопку работает (команд {start} → {now})"));
        assert!(bad.is_empty(), "не прошло: {bad:#?}");
    });
}

fn cpu() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) };
    t.tv_sec as f64 * 1e3 + t.tv_nsec as f64 / 1e6
}
fn memory() -> f64 {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap();
    s.split(' ').nth(1).unwrap().parse::<f64>().unwrap() * 4096. / 1e6
}

/// Время каждого кадра в темпе 120 Гц.
struct Meter {
    name: &'static str,
    all: Vec<f64>,
    /// Процессор за кадр, мс: без пауз, когда телефон отнял ядро.
    work: Vec<f64>,
    /// Кадр целиком, процессор, подготовка окна, новых плиток, номер.
    parts: Vec<(f64, f64, f64, usize, usize)>,
    fresh: usize,
    /// Процессор, ушедший на само ожидание, в счёт не идёт.
    waits: f64,
    cpu: f64,
    start: Instant,
    skipped: usize,
}
impl Meter {
    fn new(name: &'static str) -> Meter {
        Meter { name, all: vec![], work: vec![], parts: vec![], fresh: 0, waits: 0., cpu: cpu(), start: Instant::now(), skipped: 0 }
    }
    /// Один такт экрана. Без `input` кадр рисуется, только если страница его просит.
    fn tick(&mut self, s: &mut Screen, input: Option<(TouchPhase, f32, f32)>) {
        let (t, c) = (Instant::now(), cpu());
        if input.is_none() && !rakit_page::load_now().2 {
            self.skipped += 1;
        } else {
            if let Some((phase, x, y)) = input {
                let e = TouchEvent { id: TouchId(1), phase, position: point(px(x), px(y)), ..Default::default() };
                s.w.dispatch_event(PlatformInput::Touch(e), s.cx);
            }
            s.draw();
            let drawn = t.elapsed().as_secs_f64() * 1e3;
            let k = s.w.scale_factor();
            let size = s.w.viewport_size().map(|v| DevicePixels((v.as_f32() * k).round() as i32));
            s.gpu.borrow_mut().render_scene(s.w.rendered_scene(), size).unwrap();
            self.all.push(t.elapsed().as_secs_f64() * 1e3);
            self.work.push(cpu() - c);
            let fresh = rakit_page::load_now().1;
            self.fresh += fresh;
            self.parts.push((t.elapsed().as_secs_f64() * 1e3, cpu() - c, drawn, fresh, self.parts.len()));
            // Экран сам ждёт видеокарту, а без окна память кадров копится, пока её не подождать.
            if self.all.len() % 30 == 0 {
                s.gpu.borrow_mut().render_scene_to_image(s.w.rendered_scene(), size).unwrap();
                self.waits += cpu() - c - self.work[self.work.len() - 1];
            }
        }
        std::thread::sleep(Duration::from_micros(8333).saturating_sub(t.elapsed()));
    }
    fn end(mut self) {
        let wall = self.start.elapsed().as_secs_f64() * 1e3;
        let load = (cpu() - self.cpu - self.waits) / wall * 100.;
        let n = self.all.len();
        if n == 0 {
            println!("{:<34} кадров не рисует, процессор {load:.1}%; память {:.0} МБ", self.name, memory());
            return;
        }
        let late = |ms: f64| self.all.iter().filter(|v| **v > ms).count();
        let (l120, l60) = (late(8.33), late(16.67));
        let mean = self.all.iter().sum::<f64>() / n as f64;
        self.all.sort_by(f64::total_cmp);
        self.work.sort_by(f64::total_cmp);
        let at = |v: &[f64], q: f64| v[((v.len() - 1) as f64 * q) as usize];
        println!(
            "{:<34} кадров {n:>4} (пропуск {}), ср {mean:.1} p50 {:.1} p95 {:.1} p99 {:.1} худший {:.1} мс (работа процессора p50 {:.1} p95 {:.1} худший {:.1}); дольше 8,3: {l120}, 16,7: {l60}; плиток нарисовано {}, живёт {}; процессор {load:.0}%",
            self.name, self.skipped, at(&self.all, 0.5), at(&self.all, 0.95), at(&self.all, 0.99), at(&self.all, 1.), at(&self.work, 0.5), at(&self.work, 0.95), at(&self.work, 1.), self.fresh, rakit_page::load_now().0
        );
        self.parts.sort_by(|a, b| b.1.total_cmp(&a.1));
        println!("    память {:.0} МБ; самые тяжёлые (кадр, процессор, подготовка, плиток, номер): {:.1?}", memory(), &self.parts[..n.min(4)]);
    }
}

/// Запускать отдельно и на настоящем драйвере: `measure_demo` и `measure_long`.
fn run(name: &'static str, html: Option<(String, String)>) {
    println!("== {name}, 1080×2392, память до {:.0} МБ", memory());
    let html_is_demo = html.is_none();
    page(html, 540., 1196., move |s| {
        let mut m = Meter::new("открытие");
        m.tick(s, Some((Cancelled, 0., 0.)));
        m.end();
        let mut m = Meter::new("покой, 3 с");
        (0..360).for_each(|_| m.tick(s, None));
        m.end();
        let mut m = Meter::new("медленная протяжка");
        m.tick(s, Some((Started, 270., 1000.)));
        (1..=240).for_each(|i| m.tick(s, Some((Moved, 270., 1000. - 3. * i as f32))));
        m.tick(s, Some((Ended, 270., 280.)));
        m.end();
        let mut m = Meter::new("10 быстрых свайпов с инерцией");
        for n in 0..10 {
            let (from, d) = if n < 5 { (1000., -40.) } else { (300., 40.) };
            m.tick(s, Some((Started, 270., from)));
            (1..=12).for_each(|i| m.tick(s, Some((Moved, 270., from + d * i as f32))));
            m.tick(s, Some((Ended, 270., from + d * 12.)));
            (0..45).for_each(|_| m.tick(s, None));
        }
        m.end();
        let mut m = Meter::new("после свайпов, 3 с");
        (0..360).for_each(|_| m.tick(s, None));
        m.end();
        if html_is_demo {
            rakit_page::probe(|ui, _, _| ui.set("app", "motion", true));
            s.draw();
            let mut m = Meter::new("значок крутится, 3 с");
            (0..360).for_each(|_| m.tick(s, None));
            m.end();
            rakit_page::probe(|ui, d, _| ui.set_scroll(ui.query(d, "body").unwrap(), 0., 9999.));
        }
        // Видеокарта: много одинаковых кадров подряд и одно ожидание в конце.
        let size = s.w.viewport_size().map(|v| DevicePixels((v.as_f32() * 2.).round() as i32));
        let gpu = |n: usize| {
            let t = Instant::now();
            (0..n).for_each(|_| s.gpu.borrow_mut().render_scene(s.w.rendered_scene(), size).unwrap());
            s.gpu.borrow_mut().render_scene_to_image(s.w.rendered_scene(), size).unwrap();
            t.elapsed().as_secs_f64() * 1e3
        };
        gpu(5);
        let (a, b) = (gpu(1), gpu(61));
        println!("видеокарта: кадр {:.2} мс; память после {:.0} МБ", (b - a) / 60., memory());
    });
}

#[test]
#[ignore]
fn measure_demo() {
    run("пример", None);
}
#[test]
#[ignore]
fn measure_leak() {
    let empty = ("<!DOCTYPE html><html><head><link rel='stylesheet' href='s.css'></head><body><p>пусто</p></body></html>".to_string(), String::new());
    page(Some(empty), 540., 1196., |s| {
        let mut m = Meter::new("пустая страница");
        (0..60).for_each(|_| m.tick(s, Some((Cancelled, 0., 0.))));
        m.end();
    });
    page(Some(long_page()), 540., 1196., |s| {
        for name in ["свайпы, круг 1", "круг 2", "круг 3", "круг 4"] {
            let mut m = Meter::new(name);
            for n in 0..14 {
                let (from, d) = if n < 7 { (1000., -40.) } else { (300., 40.) };
                m.tick(s, Some((Started, 270., from)));
                (1..=12).for_each(|i| m.tick(s, Some((Moved, 270., from + d * i as f32))));
                m.tick(s, Some((Ended, 270., from + d * 12.)));
                (0..45).for_each(|_| m.tick(s, None));
            }
            m.end();
        }
    });
}
#[test]
#[ignore]
fn measure_long() {
    run("300 строк", Some(long_page()));
}

/// Клавиши без поля, «Назад», ошибка в шапке и уборка плиток.
/// Полный экран закрывается раньше страницы, а страница без своего `data-on-back` просит закрыть её.
#[test]
fn back_leaves_fullscreen_then_the_page() {
    let html = "<!DOCTYPE html><html><body><div id='a'>a</div></body></html>";
    page(Some((html.into(), String::new())), 393., 851., |s| {
        s.draw();
        let core = s.core.clone();
        let root = s.w.root::<Root>().flatten().unwrap();
        lock(&core).fullscreen = true;
        for asked in [0, 1] {
            let before = s.opened();
            assert!(root.update(s.cx, |root, cx| root.back(cx)) && !lock(&core).fullscreen);
            assert_eq!(s.opened() - before, asked);
        }
    });
}

/// Окошко профайлера берёт касания раньше страницы под ним.
#[test]
fn profiler_window_is_dragged_tapped_and_closed() {
    let _one = prof::ONE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let html = "<!DOCTYPE html><html><body><div id='a'>a</div></body></html>";
    page(Some((html.into(), String::new())), 393., 851., |s| {
        let root = s.w.root::<Root>().flatten().unwrap();
        root.update(s.cx, |root, cx| root.handle(UiCommand::ToggleHud, cx));
        s.draw();
        s.draw();
        let look = |s: &Screen| {
            let r = root.read(s.cx);
            let b = r.prof_float.shown.get();
            (b.origin.x.as_f32(), b.origin.y.as_f32(), b.size.width.as_f32(), r.prof_open, r.hud)
        };
        let (x, y, w, open, hud) = look(s);
        assert!(hud && !open && x + w <= 393.);
        s.drag((x + 20., y + 14.), (-10., 30.), 10);
        s.touch(Ended, x - 80., y + 314.);
        assert_eq!(look(s), (x - 100., y + 300., w, false, true));
        // Касание разворачивает, крестик закрывает.
        s.touch(Started, x - 80., y + 314.);
        s.touch(Ended, x - 80., y + 314.);
        s.draw();
        let (x, y, w, open, _) = look(s);
        assert!(open && x >= 0. && x + w <= 393.);
        s.touch(Started, x + w - 28., y + 38.);
        s.touch(Ended, x + w - 28., y + 38.);
        assert!(!look(s).4 && !prof::enabled());
    });
}

#[test]
fn keys_errors_and_cleanup() {
    let html = "<!DOCTYPE html><html><head><link rel='stylesheet' href='s.css'></head><body data-model='app'><button id='a' data-on-click='run(\"x\")'>a</button><button id='b' data-on-click='nope()'>b</button><div id='z'></div></body></html>";
    let css = "body{margin:0;height:100vh;overflow:auto} button{display:block;height:40px} #z{width:300px;height:9000px;border-radius:9px;background-image:linear-gradient(red,blue)}";
    let kept = Rc::new(Cell::new((0, 0)));
    let (out, seen) = (kept.clone(), kept.clone());
    page_then(
        Some((html.into(), css.into())),
        393.,
        851.,
        move |s| {
            let core = s.core.clone();
            s.draw();
            let text = |s: &mut Screen, t: &str| {
                lock(&core).ime_event(ImeEvent::Direct(t.into()));
                s.draw();
            };
            let before = s.opened();
            rakit_page::probe(|ui, d, _| ui.set_focus(ui.query(d, "#a")));
            text(s, "\n");
            text(s, " ");
            assert!(lock(&core).hardware_key(&keys::Key { code: 23, ..Default::default() }));
            assert_eq!(s.opened() - before, 3, "Enter, пробел и центр крестовины нажимают кнопку");
            s.tap("#b");
            // Без экрана заказанный кадр рисуем сами.
            assert!(rakit_page::STALE.load(std::sync::atomic::Ordering::Relaxed), "кадр для ошибки заказан");
            s.draw();
            let (_, errors) = rakit_page::told();
            assert!(!rakit_page::STALE.load(std::sync::atomic::Ordering::Relaxed), "лишних кадров нет");
            assert_eq!(errors, ["неизвестная функция nope()"], "ошибка видна без нового касания");
            for i in 0..12 {
                s.set_scroll("body", 0., i as f32 * 300.);
            }
            kept.set((rakit_page::load_now().0, 0));
        },
        move |window, mut cx| {
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(2200) {
                run_tasks();
                std::thread::sleep(Duration::from_millis(10));
            }
            out.set((out.get().0, rakit_page::load_now().0));
            let _ = window.update(&mut cx, |_, w, cx| {
                w.refresh();
                w.draw(cx);
            });
        },
    );
    let (before, after) = seen.get();
    println!("плиток {before}, в покое {after}");
    assert!(after > 0 && after < before, "{before} -> {after}");
}

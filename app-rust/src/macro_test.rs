//! Редактор макросов без телефона: настоящие касания по настоящей раскладке.
//! С `MACRO_PNG=папка` сохраняет кадры картинками.
use super::*;
use crate::{
    macro_editor::Sheet,
    macro_ui::PLACES,
    macros::{Book, Mode},
    rakit_test::{later, Gpu, Lent},
};
use gpui::{point, AnyWindowHandle, DevicePixels, PlatformHeadlessRenderer, PlatformInput, TouchEvent, TouchId, TouchPhase::*};
use std::{cell::RefCell, time::{Duration, Instant}};

struct Screen<'a> {
    w: &'a mut Window,
    cx: &'a mut App,
    gpu: Gpu,
    core: Shared,
}
impl Screen<'_> {
    fn draw(&mut self) {
        PLACES.with(|p| p.borrow_mut().clear());
        self.w.refresh();
        self.w.draw(self.cx).clear(self.cx);
    }
    fn touch(&mut self, phase: gpui::TouchPhase, x: f32, y: f32) {
        let e = TouchEvent { id: TouchId(1), phase, position: point(px(x), px(y)), ..Default::default() };
        // Как в `platform_wrap`: первой касание видит своя клавиатура.
        if !softkeys::touch(&e) {
            self.w.dispatch_event(PlatformInput::Touch(e), self.cx);
        }
        self.draw();
    }
    fn hold(&mut self, phase: gpui::TouchPhase, from: f32, to: f32, y: f32) {
        let e = gpui::LongPressEvent { phase, start_position: point(px(from), px(y)), position: point(px(to), px(y)), ..Default::default() };
        self.w.dispatch_event(PlatformInput::LongPress(e), self.cx);
        self.draw();
    }
    fn root<T>(&mut self, f: impl FnOnce(&mut Root, &mut Context<Root>) -> T) -> T {
        let root = self.w.root::<Root>().flatten().unwrap();
        root.update(self.cx, f)
    }
    fn place(&self, id: &str) -> (f32, f32) {
        let b = PLACES.with(|p| p.borrow().get(id).copied()).unwrap_or_else(|| panic!("нет {id}"));
        (b.center().x.as_f32(), b.center().y.as_f32())
    }
    fn tap(&mut self, id: &str) {
        let (x, y) = self.place(id);
        let size = self.w.viewport_size();
        assert!((0. ..size.width.as_f32().max(360.)).contains(&x) && (0. ..size.height.as_f32().max(760.)).contains(&y), "{id} за экраном: {x} {y}");
        self.touch(Started, x, y);
        self.touch(Ended, x, y);
    }
    fn editor<T>(&self, f: impl FnOnce(&mut macro_editor::Editor) -> T) -> T {
        f(lock(&self.core).editor.as_mut().expect("редактор открыт"))
    }
    fn plan(&self) -> String {
        self.editor(|e| {
            let one = |r: &macro_editor::Row| match r {
                macro_editor::Row::Step(s) => format!("{} ", macro_ui::value(&e.book, s)),
                macro_editor::Row::Open(n) => format!("{n}["),
                macro_editor::Row::End => "] ".into(),
            };
            e.rows.iter().map(one).collect()
        })
    }
    fn shot(&mut self, name: &str) {
        let Ok(dir) = std::env::var("MACRO_PNG") else { return };
        let k = self.w.scale_factor();
        let size = self.w.viewport_size().map(|v| DevicePixels((v.as_f32() * k).round() as i32));
        let image = self.gpu.borrow_mut().render_scene_to_image(self.w.rendered_scene(), size).unwrap();
        image.save(format!("{dir}/{name}.png")).unwrap();
    }
}

fn book() -> Book {
    serde_json::from_value(serde_json::json!({"macros":[
        {"label":"Обновить всё","steps":[{"t":"text","s":"pacman -Syu\r"},{"t":"prompt"},{"t":"text","s":"claude\r"}]},
        {"label":"Ctrl+C","steps":[{"t":"combo","k":"C","mods":"CTRL"}]},
        {"label":"Вниз","mode":"hold","steps":[{"t":"key","k":"DOWN"}]},
        {"label":"Опрос","mode":"loop","steps":[{"t":"repeat","n":3,"steps":[{"t":"key","k":"ENTER"},{"t":"delay","ms":500}]},{"t":"clip"}]}
    ]}))
    .unwrap()
}

fn screen(f: impl FnOnce(&mut Screen) + 'static) {
    screen_then(f, |_, _, _| {});
}

fn screen_then(f: impl FnOnce(&mut Screen) + 'static, after: impl FnOnce(AnyWindowHandle, gpui::AsyncApp, Shared) + 'static) {
    screen_sized(360., 760., f, after);
}

fn screen_sized(width: f32, height: f32, f: impl FnOnce(&mut Screen) + 'static, after: impl FnOnce(AnyWindowHandle, gpui::AsyncApp, Shared) + 'static) {
    let mut sessions = SessionManager::new();
    let sid = sessions.add_session(24, 80, 100).unwrap();
    let bounds = Arc::new(Mutex::new(SplitRect::new(0., 0., 360., 760.)));
    let core = split_test::test_core(sessions, PaneManager::new(sid), bounds);
    lock(&core).config.macros = book().into();
    let gpu: Gpu = Rc::new(RefCell::new(gpui_wgpu::WgpuHeadlessRenderer::new().unwrap()));
    let lent = gpu.clone();
    let text = gpui_wgpu::CosmicTextSystem::new("Roboto");
    let fonts = gpui_mobile::android::platform::system_fonts().iter().map(|f| std::borrow::Cow::Borrowed(*f)).collect();
    gpui::PlatformTextSystem::add_fonts(&text, fonts).unwrap();
    let platform = gpui::bench_platform(Some(Box::new(move || Ok(Some(Box::new(Lent(lent.clone())) as _)))), Arc::new(text));
    Application::with_platform(platform_wrap::TerminalPlatform::wrap(platform)).run(move |cx| {
        let model = core.clone();
        let area = gpui::Bounds { origin: point(px(0.), px(0.)), size: gpui::size(px(width), px(height)) };
        let options = WindowOptions { window_bounds: Some(gpui::WindowBounds::Windowed(area)), ..Default::default() };
        let window: AnyWindowHandle = cx
            .open_window(options, move |_, cx| {
                cx.new(|_| {
                    let mut root = Root::new(model);
                    (root.page, root.toolbar_visible) = (ToolbarPage::Macros, true);
                    root
                })
            })
            .unwrap()
            .into();
        let shared = core.clone();
        window.update(cx, |_, w, cx| f(&mut Screen { w, cx, gpu, core })).unwrap();
        let app = cx.to_async();
        later(move || after(window, app, shared));
    });
}

/// Телефон боком: клавиши в один ряд, под камеру и кнопки Android ничего не заезжает,
/// своя клавиатура прозрачна, а строка с курсором всегда над ней.
#[test]
fn sideways_keeps_room_for_the_terminal() {
    screen_sized(850., 384., |s| {
        i18n::set(i18n::Lang::Ru);
        let mut data = widgets::test::Filled::new();
        widgets::set_enabled(true);
        let k = s.w.scale_factor();
        jni_bridge::TEST_SIDES.set([46., 47.].map(|v: f32| (v * k) as i32));
        let (tx, typed) = std::sync::mpsc::channel();
        {
            let mut c = lock(&s.core);
            let session = c.sessions.active_mut().unwrap();
            (session.running, session.writer_tx) = (true, Some(tx));
            for i in 0..60 {
                session.feed(format!("\x1b[3{}m{i:>3}\x1b[0m  drwxr-xr-x  2 user user  3452  /usr/share/doc/package-{i}\r\n", i % 7 + 1).as_bytes());
            }
            session.feed(b"user@arch ~ > ");
        }
        s.root(|r, _| r.page = ToolbarPage::ExtraKeys);
        s.draw();
        data.refresh();
        (0..3).for_each(|_| s.draw());
        s.shot("l1-keys");
        let chip = |name: &str| widget_view::probe(|ui, d, at| {
            let r = ui.find(d, &format!("chip-{name}")).and_then(|e| ui.bounds(e)).unwrap();
            (r.x + at.x.as_f32(), r.x + r.w + at.x.as_f32())
        });
        assert!(chip("mem").0 >= 46. && chip("clock").1 <= 803.);
        let size = |s: &Screen| lock(&s.core).sessions.active().unwrap().parser.screen().size();
        let full = size(s);
        assert!(full.0 >= 16, "строк {}", full.0);
        for (page, name) in [(ToolbarPage::Macros, "l2-macros"), (ToolbarPage::TextInput, "l3-text"), (ToolbarPage::ExtraKeys, "l1-again")] {
            s.root(|r, _| { r.page = page; r.sync_route() });
            s.draw();
            s.shot(name);
        }

        // Своя клавиатура ложится поверх: размер терминала прежний. Под непрозрачной строка с курсором
        // поднимается, а под прозрачной терминал остаётся на месте.
        s.root(|r, _| { r.own_keyboard = true; r.set_keyboard(true) });
        (0..2).for_each(|_| s.draw());
        s.shot("l4-keyboard");
        assert!(softkeys::shown() && size(s) == full);
        let top = 384. - softkeys::height(true);
        let cursor = |s: &mut Screen| {
            let row = f32::from(lock(&s.core).sessions.active().unwrap().parser.screen().cursor_position().0);
            s.root(|r, _| {
                let id = lock(&r.core).panes.as_ref().unwrap().focused_id();
                let cache = r.pane_caches[&id].lock().unwrap();
                cache.origin_y + (row + 1.) * cache.ch
            })
        };
        assert!(cursor(s) > 340., "{}", cursor(s));
        s.root(|r, _| r.glass_keys = false);
        (0..2).for_each(|_| s.draw());
        s.shot("l5-solid");
        let edge = top - softpanel::height(&lock(&s.core), true);
        assert!((edge - 20. ..=edge + 0.1).contains(&cursor(s)), "курсор {} клавиши {edge}", cursor(s));
        s.root(|r, _| r.glass_keys = true);
        s.draw();
        typed.try_iter().for_each(drop);
        let tap = |name: &str| {
            for phase in [Started, Ended] {
                assert!(softkeys::touch(&TouchEvent { id: TouchId(9), phase, position: softkeys::spot(name), ..Default::default() }));
            }
        };
        let sent = |typed: &std::sync::mpsc::Receiver<Vec<u8>>| String::from_utf8(typed.try_iter().flatten().collect()).unwrap();
        // Shift на одну букву, Ctrl+С не зависит от языка, стрелка и Enter.
        ["shift", "й", "й", "Ctrl", "с", "→", "ввод", "стереть", "Home"].map(tap);
        assert_eq!(sent(&typed), "Йй\x03\x1b[C\r\x7f\x1b[H");
        let finger = |id: u64, phase, x: f32, y: f32| softkeys::touch(&TouchEvent { id: TouchId(id), phase, position: point(px(x), px(y)), ..Default::default() });
        assert!(!finger(3, Started, 300., top - 20.), "над клавишами касание идёт терминалу");
        // Под меню клавиатура молчит, а на странице уступает и потом возвращается.
        s.root(|r, cx| r.handle(UiCommand::OpenContextMenu, cx));
        s.draw();
        assert!(!finger(4, Started, 300., top + 60.));
        s.root(|r, cx| r.handle(UiCommand::CancelModal, cx));
        s.root(|r, cx| r.handle_page(PageCmd::OpenMod(pages::PageKind::Settings), cx));
        s.draw();
        s.shot("l6-settings");
        assert!(!softkeys::shown());
        s.root(|r, cx| r.handle_page(PageCmd::Close, cx));
        (0..2).for_each(|_| s.draw());
        assert!(softkeys::shown());
        tap("спрятать");
        s.draw();
        assert!(!softkeys::shown() && !s.root(|r, _| r.keyboard_shown));

        data.ask("mem");
        data.refresh();
        (0..3).for_each(|_| s.draw());
        s.shot("l7-card");
        widget_view::close();
        s.root(|r, cx| r.handle(UiCommand::OpenDrawer, cx));
        s.draw();
        s.shot("l8-drawer");
        widgets::set_enabled(false);
    }, |_, _, _| {});
}

/// Прозрачная панель внизу, телефон стоит прямо.
#[test]
fn glass_keys_do_not_hide_the_cursor() {
    screen(|s| {
        let rows = |s: &Screen| lock(&s.core).sessions.active().unwrap().parser.screen().size().0;
        s.root(|r, _| (r.page, r.glass_keys) = (ToolbarPage::ExtraKeys, false));
        s.draw();
        let before = rows(s);
        s.root(|r, _| r.glass_keys = true);
        s.draw();
        assert!(rows(s) > before + 3, "терминал под клавишами");
        for i in 0..80 {
            lock(&s.core).sessions.active_mut().unwrap().feed(format!("{i:>3}  drwxr-xr-x  /usr/share/doc/{i}\r\n").as_bytes());
        }
        s.draw();
        s.shot("g1-bottom");
        lock(&s.core).sessions.active_mut().unwrap().feed(b"\x1b[H");
        s.draw();
        s.shot("g2-through");
        s.root(|r, _| r.dark = false);
        s.draw();
        s.shot("g3-light");
    });
}

/// Клавиатура телефона поверх терминала, телефон стоит прямо.
#[test]
fn phone_keyboard_types_over_the_terminal() {
    screen(|s| {
        i18n::set(i18n::Lang::Ru);
        let (tx, typed) = std::sync::mpsc::channel();
        {
            let mut c = lock(&s.core);
            let session = c.sessions.active_mut().unwrap();
            (session.running, session.writer_tx) = (true, Some(tx));
            for i in 0..80 {
                session.feed(format!("{i:>3}  drwxr-xr-x  /usr/share/doc/{i}\r\n").as_bytes());
            }
            session.feed(b"user@arch ~ > ");
        }
        s.root(|r, _| r.page = ToolbarPage::ExtraKeys);
        s.draw();
        let rows = |s: &Screen| lock(&s.core).sessions.active().unwrap().parser.screen().size().0;
        // Прозрачной панели терминал места не уступает, обычной уступает, а клавиатуре никогда.
        for glass in [true, false] {
            s.root(|r, _| r.glass_keys = glass);
            s.draw();
            let before = rows(s);
            s.root(|r, _| { r.own_keyboard = true; r.set_keyboard(true) });
            (0..2).for_each(|_| s.draw());
            assert!(softkeys::shown() && rows(s) == before, "{glass}");
            s.shot(if glass { "k1-glass" } else { "k2-solid" });
            s.root(|r, _| r.set_keyboard(false));
        }
        s.root(|r, cx| { r.handle(UiCommand::ToggleGlassKeys, cx); r.set_keyboard(true) });
        (0..2).for_each(|_| s.draw());
        assert!(s.root(|r, _| r.glass_keys));

        typed.try_iter().for_each(drop);
        let sent = || String::from_utf8(typed.try_iter().flatten().collect()).unwrap();
        let finger = |id: u64, phase, name: &str, dx: f32| {
            let position = softkeys::spot(name) + point(px(dx), px(0.));
            assert!(softkeys::touch(&TouchEvent { id: TouchId(id), phase, position, ..Default::default() }), "{name} {phase:?}");
        };
        let tap = |name: &str| {
            // Место запоминается: страница меняется уже при касании.
            let position = softkeys::spot(name);
            for phase in [Started, Ended] {
                assert!(softkeys::touch(&TouchEvent { id: TouchId(9), phase, position, ..Default::default() }), "{name}");
            }
        };
        let hold = || std::thread::sleep(std::time::Duration::from_millis(330));
        // Буква набирается, когда палец поднят, а на экране видна сразу.
        finger(1, Started, "й", 0.);
        assert_eq!(sent(), "");
        s.draw();
        s.shot("k3-pressed");
        lock(&s.core).ui.keys_look = softkeys::Look::Outline;
        s.draw();
        s.shot("k3-outline");
        // На светлом терминале клавиши тёмные по светлому.
        let night = std::mem::replace(&mut lock(&s.core).config.palette, crate::config::ColorPalette::default_light());
        s.draw();
        s.shot("k3-outline-light");
        lock(&s.core).ui.keys_look = softkeys::Look::Neon;
        s.draw();
        s.shot("k3-neon-light");
        lock(&s.core).config.palette = night;
        // Снимок рисуется долго, нажатие за это время стало бы долгим. Отменённое не набирает ничего.
        finger(1, Cancelled, "й", 0.);
        assert_eq!(sent(), "");
        tap("й");
        assert_eq!(sent(), "й");
        // Быстрый набор: второй палец лёг раньше, чем поднялся первый.
        finger(1, Started, "е", 0.);
        finger(2, Started, "н", 0.);
        finger(2, Ended, "н", 0.);
        finger(1, Ended, "е", 0.);
        // Палец съехал на соседнюю букву.
        finger(1, Started, "к", 0.);
        finger(1, Moved, "у", 0.);
        finger(1, Ended, "у", 0.);
        assert_eq!(sent(), "ену");
        // Долгое нажатие: сразу цифра из угла, до следующего варианта надо довести палец.
        finger(1, Started, "е", 0.);
        hold();
        s.draw();
        s.shot("k4-variants");
        finger(1, Ended, "е", 0.);
        finger(1, Started, "е", 0.);
        hold();
        finger(1, Moved, "е", 38.);
        finger(1, Ended, "е", 38.);
        assert_eq!(sent(), "5ё");
        finger(1, Started, ".", 0.);
        hold();
        s.draw();
        s.shot("k4-dot");
        finger(1, Ended, ".", 0.);
        assert_eq!(sent().chars().count(), 1);
        // Палец по пробелу двигает курсор, сам пробел при этом не набирается.
        finger(1, Started, "пробел", 0.);
        finger(1, Moved, "пробел", 25.);
        finger(1, Moved, "пробел", 8.);
        finger(1, Ended, "пробел", 8.);
        assert_eq!(sent(), "\x1b[C\x1b[C\x1b[D");
        tap("пробел");
        // Shift держат: заглавные идут, пока палец на нём.
        finger(1, Started, "shift", 0.);
        tap("й");
        tap("ц");
        s.draw();
        s.shot("k5-shift");
        finger(1, Ended, "shift", 0.);
        tap("й");
        assert_eq!(sent(), " ЙЦй");
        // Стирание повторяется, пока держат.
        finger(1, Started, "стереть", 0.);
        std::thread::sleep(std::time::Duration::from_millis(480));
        finger(1, Ended, "стереть", 0.);
        let erased = sent();
        assert!(erased.len() >= 3 && erased.chars().all(|c| c == '\x7f'), "{erased:?}");
        // Символы и цифры; пробел возвращает буквы.
        tap("?123");
        s.draw();
        s.shot("k6-symbols");
        tap("/");
        tap("=\\<");
        s.draw();
        s.shot("k7-more");
        tap("|");
        tap("?123");
        tap("1234");
        s.draw();
        s.shot("k8-digits");
        tap("7");
        tap("АБВ");
        tap("?123");
        tap("пробел");
        tap("й");
        assert_eq!(sent(), "/|7 й");
        // Полоска: вторая половина, кнопка прозрачности.
        tap("Esc");
        tap("ещё");
        s.draw();
        s.shot("k9-strip");
        tap("End");
        assert_eq!(sent(), "\x1b\x1b[F");
        tap("стекло");
        s.draw();
        assert!(!s.root(|r, _| r.glass_keys));
        // Английский, непрозрачная, светлая тема.
        tap("ещё");
        tap("язык");
        s.root(|r, _| r.dark = false);
        s.draw();
        s.shot("k10-light");
        // У самой кромки экрана касание тоже достаётся букве.
        for phase in [Started, Ended] {
            let position = point(px(1.), softkeys::spot("a").y);
            assert!(softkeys::touch(&TouchEvent { id: TouchId(1), phase, position, ..Default::default() }));
        }
        assert_eq!(sent(), "a");
        // Долгое нажатие на язык возвращает клавиатуру Android, и выбор запоминается.
        finger(1, Started, "язык", 0.);
        hold();
        finger(1, Ended, "язык", 0.);
        s.draw();
        assert!(!softkeys::shown() && s.root(|r, _| r.keyboard_shown && !r.own_keyboard));
        assert_eq!(sent(), "");
        // Вид прозрачной клавиатуры выбирается в настройках.
        pages::open(&s.core, pages::PageKind::Settings);
        lock(&s.core).pages.field = "клавиатур".into();
        s.root(|r, cx| r.handle_page(PageCmd::KeysLook(softkeys::Look::Outline), cx));
        s.draw();
        s.shot("k11-settings");
        assert_eq!(lock(&s.core).ui.keys_look, softkeys::Look::Outline);
    });
}

/// Панелька над буквами: макросы в одно касание, текст, перевод и калькулятор на одном месте, терминал не сдвигается.
#[test]
fn keyboard_holds_macros_calculator_and_translator() {
    use softkeys::Tab;
    screen(|s| {
        i18n::set(i18n::Lang::Ru);
        let (tx, typed) = std::sync::mpsc::channel();
        {
            let mut c = lock(&s.core);
            let session = c.sessions.active_mut().unwrap();
            (session.running, session.writer_tx) = (true, Some(tx));
            for i in 0..60 {
                session.feed(format!("{i:>3}  drwxr-xr-x  /usr/share/doc/{i}\r\n").as_bytes());
            }
            session.feed(b"user@arch ~ > ");
        }
        // Нижняя панель спрятана: на клавиатуре всё равно есть всё.
        s.root(|r, _| { (r.page, r.toolbar_visible, r.own_keyboard) = (ToolbarPage::ExtraKeys, false, true); r.set_keyboard(true) });
        (0..2).for_each(|_| s.draw());
        let rows = |s: &Screen| lock(&s.core).sessions.active().unwrap().parser.screen().size().0;
        let before = rows(s);
        let core = s.core.clone();
        let state = || {
            let c = lock(&core);
            (c.dock(), c.no_letters())
        };
        let sent = |wait: bool| {
            if wait {
                std::thread::sleep(Duration::from_millis(150));
            }
            String::from_utf8(typed.try_iter().flatten().collect()).unwrap()
        };
        let tap = |name: &str| {
            let position = softkeys::spot(name);
            for phase in [Started, Ended] {
                assert!(softkeys::touch(&TouchEvent { id: TouchId(9), phase, position, ..Default::default() }), "{name}");
            }
        };
        sent(false);
        // Макрос в одно касание, буквы на месте.
        s.shot("p0-dock");
        assert_eq!(state(), (Some(Tab::Macros), false));
        s.tap("softdock-macro-1");
        assert_eq!(sent(true), "\x03");
        tap("й");
        assert_eq!(sent(false), "й");
        // Макрос с удержанием работает, пока держат: панелька на экране, и его ничто не прерывает.
        s.root(|r, cx| r.handle(UiCommand::Macro(2, macro_player::Trigger::Hold), cx));
        s.root(|r, _| r.sync_route());
        s.draw();
        s.shot("p0-running");
        assert!(lock(&s.core).player.active(2));
        s.tap("softdock-stop");
        assert!(!lock(&s.core).player.active(2));
        // Правка открывается отсюда же, после неё панелька на месте.
        s.tap("softdock-edit");
        (0..2).for_each(|_| s.draw());
        assert!(lock(&s.core).editor.is_some() && !softkeys::shown());
        while lock(&s.core).editor.is_some() {
            s.root(|r, cx| r.back(cx));
        }
        // Редактор читает макросы с диска.
        lock(&s.core).config.macros = book().into();
        (0..3).for_each(|_| s.draw());
        assert!(softkeys::shown() && state() == (Some(Tab::Macros), false));
        // Кнопка на полоске прячет и возвращает панельку одним касанием, буквы не двигаются.
        let key = softkeys::spot("й");
        tap("панель");
        s.draw();
        s.shot("p0-hidden");
        assert!(state() == (None, false) && softkeys::shown() && softkeys::spot("й") == key);
        tap("панель");
        s.draw();
        assert!(state() == (Some(Tab::Macros), false) && softkeys::spot("й") == key);
        // Сетка на месте букв: полоска жива, а касания сетки клавиатура не забирает.
        s.tap("softdock-full");
        s.draw();
        s.shot("p1-grid");
        assert_eq!(state(), (Some(Tab::Macros), true));
        sent(false);
        tap("Esc");
        assert_eq!(sent(false), "\x1b");
        let (x, y) = s.place("softpanel-macro-1");
        assert!(!softkeys::touch(&TouchEvent { id: TouchId(3), phase: Started, position: point(px(x), px(y)), ..Default::default() }));
        s.tap("softpanel-macro-1");
        assert_eq!(sent(true), "\x03");
        s.tap("softdock-letters");
        assert_eq!(state(), (Some(Tab::Macros), false));

        s.tap("softdock-keys");
        s.shot("p2-keys");
        s.tap("softdock-key-0-0");
        assert_eq!(sent(true), "\x1b");
        s.tap("softdock-full");
        s.draw();
        s.shot("p2-grid");

        // Текст набирается этой же клавиатурой и уходит только по Enter.
        s.tap("softdock-text");
        s.draw();
        s.shot("p3-text-empty");
        assert_eq!(state(), (Some(Tab::Text), false));
        ["м", "и", "р", "←", "←", "стереть", "→"].iter().for_each(|k| tap(k));
        s.draw();
        s.shot("p3-text");
        assert_eq!((sent(false).as_str(), lock(&s.core).text_buf.as_str()), ("", "ир"));
        tap("т");
        tap("ввод");
        assert_eq!((sent(false).as_str(), lock(&s.core).text_buf.as_str()), ("итр", ""));
        tap("ввод");
        assert_eq!(sent(false), "\r", "пустая строка отправляет Enter");
        tap("й");
        s.draw();
        s.tap("softdock-send");
        assert_eq!(sent(false), "й");
        // Старая страница текста при своей клавиатуре открывает эту вкладку, а не клавиатуру Android.
        s.root(|r, cx| r.back(cx));
        assert_eq!(state(), (Some(Tab::Macros), false));
        s.root(|r, cx| { r.set_keyboard(false); r.handle(UiCommand::SetToolbarPage(ToolbarPage::TextInput), cx) });
        (0..2).for_each(|_| s.draw());
        assert!(softkeys::shown() && state().0 == Some(Tab::Text) && lock(&s.core).route == Route::Terminal);

        s.tap("softdock-calc");
        s.draw();
        sent(true);
        assert_eq!((rows(s), state()), (before, (Some(Tab::Calc), true)));
        for key in ["2", "5", "5", "+", "√", "9", "="] {
            if key == "=" {
                s.shot("p4-calc");
            }
            s.tap(&format!("calc-{key}"));
        }
        assert_eq!(lock(&s.core).calc.text(), "258");
        for key in ["×", "−", "1", "="] {
            s.tap(&format!("calc-{key}"));
        }
        s.tap("softpanel-answer");
        assert_eq!(sent(true), "-258", "терминалу нужен обычный минус, и без Enter");
        for key in ["C", "1", "÷", "0", "="] {
            s.tap(&format!("calc-{key}"));
        }
        s.shot("p4-error");
        assert!(lock(&s.core).calc.result().is_err());

        // Переводчик: буквы идут в строку, а не в терминал.
        s.tap("softdock-translate");
        s.draw();
        s.shot("p5-empty");
        ["shift", "м", "и", "р", "р", "стереть", "ы", "←", "стереть", "→", "стереть"].map(tap);
        assert_eq!(lock(&s.core).talk.text, "Ми");
        tap("р");
        s.draw();
        s.shot("p5-typed");
        assert_eq!(sent(false), "");
        let wait = |s: &mut Screen| {
            let from = Instant::now();
            while lock(&s.core).talk.state == talk::State::Busy {
                assert!(from.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            }
            s.draw();
        };
        tap("ввод");
        wait(s);
        s.shot("p5-done");
        assert_eq!(lock(&s.core).talk.state, talk::State::Done("[en] Мир".into()));
        tap("ввод");
        assert_eq!((sent(false).as_str(), lock(&s.core).talk.text.as_str()), ("[en] Мир", ""));
        s.draw();
        s.tap("softpanel-pair");
        s.shot("p5-languages");
        s.root(|r, cx| r.handle(UiCommand::Tool(softpanel::Tool::Language("fr")), cx));
        tap("й");
        s.draw();
        s.tap("softpanel-insert");
        wait(s);
        s.shot("p5-failed");
        assert!(matches!(lock(&s.core).talk.state, talk::State::Failed(_)));
        assert_eq!(sent(false), "");
        // Спрятанная панелька отдаёт ввод терминалу и возвращается на макросах.
        tap("панель");
        s.draw();
        tap("й");
        assert_eq!((sent(false).as_str(), state()), ("й", (None, false)));
        tap("панель");
        s.draw();
        assert_eq!(state(), (Some(Tab::Macros), false));
        // «Назад» возвращает буквы и ввод, а потом прячет клавиатуру.
        s.tap("softdock-calc");
        assert!(s.root(|r, cx| r.back(cx)) && softkeys::shown() && state() == (Some(Tab::Macros), false));
        s.root(|r, _| (r.glass_keys, r.dark) = (false, false));
        s.draw();
        s.shot("p6-light");
        s.tap("softdock-calc");
        s.draw();
        s.shot("p6-light-calc");
        s.root(|r, cx| r.back(cx));
        assert!(s.root(|r, cx| r.back(cx)) && !softkeys::shown());
    });
}

/// Строка панельки ведёт себя как поле Android: курсор и выделение под пальцем, меню правки.
/// Всплывающие меню стоят над панелькой и не закрывают её.
#[test]
fn keyboard_line_works_like_an_android_field() {
    use softkeys::Tab;
    screen(|s| {
        i18n::set(i18n::Lang::Ru);
        let (tx, typed) = std::sync::mpsc::channel();
        {
            let mut c = lock(&s.core);
            let session = c.sessions.active_mut().unwrap();
            (session.running, session.writer_tx) = (true, Some(tx));
            session.feed(b"user@arch ~ > hello world");
        }
        s.root(|r, cx| { r.own_keyboard = true; r.set_keyboard(true); r.handle(UiCommand::KeysPanel(Some(Tab::Text)), cx) });
        (0..2).for_each(|_| s.draw());
        let core = s.core.clone();
        let tap = |name: &str| {
            for phase in [Started, Ended] {
                assert!(softkeys::touch(&TouchEvent { id: TouchId(9), phase, position: softkeys::spot(name), ..Default::default() }), "{name}");
            }
        };
        let line = || {
            let c = lock(&core);
            (c.text_buf.clone(), c.text_sel, c.text_menu)
        };
        let text = "git commit привет";
        android::set_clipboard(text);
        ["Ctrl", "м"].iter().for_each(|k| tap(k));
        s.draw();
        assert_eq!(line(), (text.into(), (text.len(), text.len()), false), "Ctrl+V вставляет в строку");
        let (_, y) = s.place("softdock-line");
        // Касание ставит курсор, ещё одно по тому же месту открывает меню со вставкой.
        s.touch(Started, 12., y);
        s.touch(Ended, 12., y);
        assert_eq!(line().1, (0, 0));
        s.touch(Started, 12., y);
        s.touch(Ended, 12., y);
        assert!(line().2);
        s.shot("f1-paste");
        // Долгое нажатие выделяет слово, меню стоит целиком над панелькой.
        s.hold(Started, 60., 60., y);
        s.hold(Ended, 60., 60., y);
        assert_eq!((line().1, line().2), ((4, 10), true), "слово под пальцем");
        s.shot("f2-word");
        let top = |s: &Screen| 760. - softkeys::height(false) - softpanel::height(&lock(&s.core), false);
        let bar = |s: &Screen| PLACES.with(|p| p.borrow()["selection-bar"]).bottom().as_f32() <= top(s);
        assert!(bar(s), "меню правки закрывает панельку");
        // Край выделения тянется пальцем и не прыгает, пока палец на месте. Начало слова стоит на 38, конец на 89.
        s.touch(Started, 84., y);
        assert_eq!(line().1, (4, 10));
        s.touch(Moved, 110., y);
        s.touch(Moved, 140., y);
        s.touch(Ended, 140., y);
        let right = line().1;
        assert!(right.0 == 4 && right.1 > 11, "правый край: {right:?}");
        s.touch(Started, 40., y);
        s.touch(Moved, 20., y);
        s.touch(Ended, 20., y);
        assert_eq!(line().1, (right.1, 0), "левый край");
        s.shot("f3-edge");
        // Меню: вырезать, вставить, всё, копировать.
        let menu = |s: &mut Screen, item| {
            s.root(|r, cx| r.handle(UiCommand::Tool(softpanel::Tool::Edit(DraftCommand::Menu(item))), cx));
            s.draw();
        };
        s.root(|r, cx| r.handle(UiCommand::Tool(softpanel::Tool::Edit(DraftCommand::Select(4, 11))), cx));
        menu(s, draft_field::CUT);
        assert_eq!((line().0.as_str(), android::get_clipboard().as_str(), line().2), ("git привет", "commit ", false));
        menu(s, draft_field::PASTE);
        assert_eq!(line().0, text);
        menu(s, draft_field::SELECT_ALL);
        assert_eq!((line().1, line().2), ((0, text.len()), true));
        s.shot("f4-all");
        menu(s, draft_field::COPY);
        assert_eq!((android::get_clipboard().as_str(), line().1), (text, (text.len(), text.len())));
        // Курсор ведут пальцем.
        s.touch(Started, 12., y);
        s.touch(Ended, 12., y);
        s.touch(Started, 14., y);
        for x in [30., 60., 90.] {
            s.touch(Moved, x, y);
        }
        s.touch(Ended, 90., y);
        let (_, at, _) = line();
        assert!(at.0 == at.1 && at.0 > 4, "курсор за пальцем: {at:?}");
        // Касание по самому курсору открывает меню, а не пропадает.
        let x = 17. + 4.;
        s.root(|r, cx| r.handle(UiCommand::Tool(softpanel::Tool::Edit(DraftCommand::Caret(0))), cx));
        s.draw();
        for phase in [Started, Ended] {
            s.touch(phase, x - 3., y);
        }
        assert!(line().2 && line().1 == (0, 0), "{:?}", line());
        // Shift со стрелкой выделяет, буква встаёт вместо выделенного, в терминал ничего не ушло.
        s.root(|r, cx| r.handle(UiCommand::Tool(softpanel::Tool::Edit(DraftCommand::Caret(text.len()))), cx));
        ["shift", "←", "←", "shift", "й"].iter().for_each(|k| tap(k));
        s.draw();
        assert_eq!(line().0.to_lowercase(), "git commit привй");
        assert_eq!(typed.try_iter().count(), 0);

        // Выделили в терминале: полоса копирования тоже над панелькой, вкладки под ней нажимаются.
        lock(&s.core).sessions.active_mut().unwrap().selection = Some((14, 18));
        s.draw();
        s.shot("f5-terminal");
        assert!(bar(s), "полоса копирования закрывает панельку");
        s.tap("softdock-translate");
        assert_eq!(lock(&s.core).talk.text, "hello");
        s.draw();
        s.shot("f6-translate");
        assert!(lock(&s.core).sessions.active().unwrap().selection.is_none());
        let (x, y) = s.place("softdock-line");
        s.hold(Started, x - 60., x - 60., y);
        s.hold(Ended, x - 60., x - 60., y);
        let sel = lock(&s.core).talk.sel;
        assert_eq!((sel, lock(&s.core).edit_menu()), ((0, 5), Some((true, true))));
        s.shot("f7-translate-word");
    });
}

/// Боком вкладки и содержимое стоят в одном ряду.
#[test]
fn keyboard_panel_fits_sideways() {
    use softkeys::Tab;
    screen_sized(850., 384., |s| {
        i18n::set(i18n::Lang::Ru);
        s.root(|r, _| { r.own_keyboard = true; r.set_keyboard(true) });
        (0..2).for_each(|_| s.draw());
        for (tab, name) in [(Tab::Macros, "q1-macros"), (Tab::Text, "q2-text"), (Tab::Calc, "q3-calc"), (Tab::Translate, "q4-translate")] {
            s.root(|r, cx| r.handle(UiCommand::KeysPanel(Some(tab)), cx));
            (0..2).for_each(|_| s.draw());
            s.shot(name);
        }
        let y = s.place("softpanel-pair").1;
        assert!((384. - softkeys::height(true) - 38. ..384. - softkeys::height(true)).contains(&y), "{y}");
        s.root(|r, cx| r.handle(UiCommand::KeysPanel(Some(Tab::Macros)), cx));
        s.root(|r, cx| r.handle(UiCommand::Tool(softpanel::Tool::Full), cx));
        s.draw();
        s.shot("q5-grid");
    }, |_, _, _| {});
}

/// Панели Android спрятаны, у экрана круглые углы: ни клавиши, ни строки, ни значки под них не попадают.
#[test]
fn round_corners_cut_nothing() {
    screen(|s| {
        i18n::set(i18n::Lang::Ru);
        let mut data = widgets::test::Filled::new();
        let k = s.w.scale_factor();
        const R: f32 = 44.;
        // Прямоугольник целиком внутри экрана с закруглениями; `soft` — радиус самого прямоугольника.
        let inside = |x0: f32, y0: f32, x1: f32, y1: f32, soft: f32| {
            [(x0, y0, 1., 1.), (x1, y0, -1., 1.), (x0, y1, 1., -1.), (x1, y1, -1., -1.)].iter().all(|&(x, y, sx, sy)| {
                // Самая дальняя точка скруглённого угла.
                let (x, y) = (x + sx * soft * 0.293, y + sy * soft * 0.293);
                let (dx, dy) = (R - x.min(360. - x), R - y.min(760. - y));
                dx <= 0. || dy <= 0. || dx.hypot(dy) <= R
            })
        };
        let size = |s: &Screen| lock(&s.core).sessions.active().unwrap().parser.screen().size();
        s.root(|r, _| { r.own_keyboard = true; r.set_keyboard(true) });
        (0..2).for_each(|_| s.draw());
        let key = |name: &str| softkeys::spot(name).y.as_f32();
        let (plain, was) = (size(s), key("ввод"));
        jni_bridge::TEST_CORNERS.set([(R * k) as i32; 4]);
        (0..2).for_each(|_| s.draw());
        s.shot("c1-keyboard");
        let up = was - key("ввод");
        assert!((8. ..=28.).contains(&up), "клавиатура поднялась на {up}");
        // Нижний ряд: отступы клавиши от своего места 2,4 и 4,1.
        let bottom = 760. - up;
        assert!(inside(5.4, bottom - 47., 354.6, bottom - 4.1, 8.5));
        assert!(size(s).0 < plain.0 && size(s).1 == plain.1, "колонок столько же");
        // Полоска виджетов стоит у самого верха, а её значки отступают от углов.
        widgets::set_enabled(true);
        s.draw();
        data.refresh();
        (0..3).for_each(|_| s.draw());
        s.shot("c2-strip");
        assert_eq!(widget_view::place(px(0.)).0, px(0.));
        let chip = |name: &str| widget_view::probe(|ui, d, _| ui.find(d, &format!("chip-{name}")).and_then(|e| ui.bounds(e)).unwrap());
        let (mem, clock) = (chip("mem"), chip("clock"));
        assert!(inside(mem.x, mem.y, 300., mem.y + mem.h, 11.) && inside(60., clock.y, clock.x + clock.w, clock.y + clock.h, 6.), "{mem:?} {clock:?}");
        widgets::set_enabled(false);
        // Панели Android на месте и сами закрывают углы: ничего не меняется.
        jni_bridge::TEST_CORNERS.set([0; 4]);
    });
}

/// Скачанный язык встаёт на глобус, удалённый с него пропадает.
#[test]
fn downloaded_languages_join_the_keyboard() {
    screen(|s| {
        i18n::set(i18n::Lang::Ru);
        let list = |s: &str| s.chars().map(|c| if c == ' ' { "\n".into() } else { format!("{c}\n") }).collect::<String>();
        layouts::put_for_test("uk", &list("йцукенгшщзхї фівапролджє ячсмитьбю"), "[popup_keys]\nг ґ\n[labels]\nalphabet: АБВ");
        layouts::put_for_test("es", &list("qwertyuiop asdfghjkl zxcvbnm"), "[extra_keys]\n2: ñ");
        layouts::put_for_test("kk", &list("ёӑӗҫӳъ-!?' йцукенгшщзх фывапролджэ ячсмитьбю"), "");
        let (tx, typed) = std::sync::mpsc::channel();
        {
            let mut c = lock(&s.core);
            let session = c.sessions.active_mut().unwrap();
            (session.running, session.writer_tx) = (true, Some(tx));
        }
        // Пока её не включили в настройках, открывается клавиатура Android.
        s.root(|r, _| r.set_keyboard(true));
        s.draw();
        assert!(!softkeys::shown());
        s.root(|r, _| { (r.glass_keys, r.own_keyboard) = (false, true); r.set_keyboard(true) });
        (0..2).for_each(|_| s.draw());
        typed.try_iter().for_each(drop);
        let sent = || String::from_utf8(typed.try_iter().flatten().collect()).unwrap();
        let tap = |name: &str| {
            let position = softkeys::spot(name);
            for phase in [Started, Ended] {
                assert!(softkeys::touch(&TouchEvent { id: TouchId(9), phase, position, ..Default::default() }), "{name}");
            }
        };
        // По кругу: русский, английский, затем скачанные по названию.
        ["язык", "q", "язык", "ñ"].map(tap);
        s.draw();
        s.shot("y1-spanish");
        ["язык", "ї", "Ctrl", "с"].map(tap);
        s.draw();
        s.shot("y2-ukrainian");
        ["язык", "ӑ", "м"].map(tap);
        s.draw();
        s.shot("y3-four-rows");
        assert_eq!(sent(), "qñї\x03ӑм");
        assert_eq!(layouts::last().as_deref(), Some("kk"));
        layouts::remove("kk");
        softkeys::forget();
        for text in [
            "el Γειά σου Κόσμε", "vi Xin chào thế giới", "kk Сәлем, әлем! Қазақша ұйқы ғылым", "cv Чӑвашла ҫӳлӗ ӑҫта", "az Salam, dünya ə ğ ı İ ş",
            "kab Azul a ameɣrad ɛ ḍ ǧ", "mk Здраво свету ѓ ќ љ њ џ ѕ", "eo Saluton ĉ ĝ ĥ ĵ ŝ ŭ", "pl Zażółć gęślą jaźń", "uz Salom oʻzbek gʻ",
        ] {
            lock(&s.core).sessions.active_mut().unwrap().feed(format!("{text}|\r\n").as_bytes());
        }
        s.root(|r, _| r.set_keyboard(false));
        s.draw();
        s.shot("y0-scripts");
        s.root(|r, _| { r.own_keyboard = true; r.set_keyboard(true) });
        s.draw();
        tap("й");
        ["язык", "q", "язык", "язык", "ї", "язык", "й"].map(tap);
        assert_eq!(sent(), "йqїй");

        lock(&s.core).pages.kind = Some(pages::PageKind::Keyboard);
        s.draw();
        s.shot("y4-page");
        lock(&s.core).pages.field = "нем".into();
        s.root(|r, _| r.dark = false);
        s.draw();
        s.shot("y5-search");
        std::fs::remove_dir_all(layouts::dir()).unwrap();
    });
}

/// Курсор поля гаснет и загорается сам, а закрытое поле таймера не держит.
#[test]
fn caret_blinks_only_while_a_field_is_open() {
    let gpu: Rc<RefCell<Option<Gpu>>> = Default::default();
    let keep = gpu.clone();
    screen_then(
        move |s| {
            lock(&s.core).editor = Some(macro_editor::Editor::new(book(), false));
            s.draw();
            s.tap("new");
            assert_eq!(caret::TIMERS.with(|t| t.get()), 0, "поле ещё закрыто");
            s.tap("add-Text");
            s.editor(|e| e.type_text("git pull"));
            s.draw();
            assert_eq!(caret::TIMERS.with(|t| t.get()), 1);
            *keep.borrow_mut() = Some(s.gpu.clone());
        },
        move |window, mut app, core| {
            let gpu = gpu.borrow_mut().take().unwrap();
            let timers = app.background_executor().clone();
            let mut frame = || {
                timers.dispatcher().as_threaded().unwrap().run_ready_main_tasks();
                window
                    .update(&mut app, |_, w, cx| {
                        w.refresh();
                        w.draw(cx).clear(cx);
                        let k = w.scale_factor();
                        let size = w.viewport_size().map(|v| DevicePixels((v.as_f32() * k).round() as i32));
                        gpu.borrow_mut().render_scene_to_image(w.rendered_scene(), size).unwrap().into_raw()
                    })
                    .unwrap()
            };
            let start = Instant::now();
            let (mut last, mut views, mut flips) = (frame(), vec![], 0);
            views.push(last.clone());
            // На занятом телефоне кадры редкие, поэтому ждём мигания, а не время.
            while flips < 3 && start.elapsed() < Duration::from_secs(12) {
                std::thread::sleep(Duration::from_millis(30));
                let now = frame();
                if now != last {
                    flips += 1;
                    if !views.contains(&now) {
                        views.push(now.clone());
                    }
                    last = now;
                }
            }
            assert_eq!(views.len(), 2, "меняется только курсор");
            let took = start.elapsed();
            assert!(flips == 3 && took > Duration::from_millis(1100), "{flips} за {took:?}");
            lock(&core).editor = None;
            let start = Instant::now();
            // Последний таймер догорает сам, на занятом телефоне позже.
            while caret::TIMERS.with(|t| t.get()) > 0 && start.elapsed() < Duration::from_secs(6) {
                frame();
                std::thread::sleep(Duration::from_millis(30));
            }
            assert_eq!(caret::TIMERS.with(|t| t.get()), 0, "поле закрыто");
        },
    );
}

#[test]
fn a_macro_is_built_from_blocks_by_touch() {
    screen(|s| {
        s.draw();
        s.shot("0-panel");
        lock(&s.core).editor = Some(macro_editor::Editor::new(book(), false));
        s.draw();
        s.shot("1-list");
        s.tap("macro-3");
        assert_eq!(s.plan(), "3[Enter 500 мс ] Буфер ");
        s.shot("2-blocks");
        s.tap("back");
        s.tap("new");
        s.shot("3-empty");
        s.tap("add-Text");
        s.editor(|e| e.type_text("git pull"));
        s.draw();
        s.shot("4-text");
        s.tap("done");
        s.tap("add-Repeat");
        s.tap("count-3");
        s.shot("5-count");
        s.tap("done");
        s.tap("add-Keys");
        s.tap("mod-CTRL");
        s.shot("6-keys");
        s.tap("key-X");
        s.tap("key-ENTER");
        s.tap("done");
        assert_eq!(s.plan(), "git pull↵ 3[Ctrl+X Enter ] ");
        s.tap("row-4");
        s.tap("add-Delay");
        s.tap("more");
        s.shot("7-delay");
        s.tap("done");
        assert_eq!(s.plan(), "git pull↵ 3[Ctrl+X Enter ] 600 мс ");
        // За край блок тащится сразу: пауза входит в повтор.
        let (x, y) = s.place("row-5");
        let left = x - 150.;
        s.touch(Started, left, y);
        s.touch(Moved, left, y - 15.);
        s.touch(Moved, left, y - 45.);
        s.shot("8-drag");
        s.touch(Ended, left, y - 45.);
        assert_eq!(s.plan(), "git pull↵ 3[Ctrl+X Enter 600 мс ] ");
        // Прокручивать пока нечего, поэтому блок несут за любое место.
        let (x, y) = s.place("row-2");
        s.touch(Started, x, y);
        s.touch(Moved, x + 5., y - 20.);
        assert_eq!(s.plan(), "git pull↵ 3[Enter 600 мс ] ");
        s.touch(Moved, x + 5., y - 50.);
        s.shot("8-carry");
        s.touch(Ended, x + 5., y - 50.);
        assert_eq!(s.plan(), "git pull↵ Ctrl+X 3[Enter 600 мс ] ");
        // Обратно, вглубь повтора.
        let ((x, y), (_, to)) = (s.place("row-1"), s.place("row-3"));
        s.touch(Started, x, y);
        s.touch(Moved, x, y + 20.);
        s.touch(Moved, x, to - 46.);
        s.touch(Ended, x, to - 46.);
        assert_eq!(s.plan(), "git pull↵ 3[Ctrl+X Enter 600 мс ] ");
        // Из набора — внутрь повтора, потом обратно в набор, чтобы удалить.
        let ((x, y), (tx, to)) = (s.place("add-Clip"), s.place("row-3"));
        s.touch(Started, x, y);
        s.touch(Moved, x, y - 30.);
        s.touch(Moved, tx, to);
        s.shot("8-take");
        s.touch(Ended, tx, to);
        assert_eq!(s.plan(), "git pull↵ 3[Ctrl+X Буфер Enter 600 мс ] ");
        let ((x, y), (_, to)) = (s.place("row-3"), s.place("add-Repeat"));
        s.touch(Started, x, y);
        s.touch(Moved, x, y + 30.);
        s.touch(Moved, x, to);
        s.shot("8-bin");
        s.touch(Ended, x, to);
        assert_eq!(s.plan(), "git pull↵ 3[Ctrl+X Enter 600 мс ] ");
        // Прерванный жест ничего не меняет.
        let (x, y) = s.place("row-1");
        s.touch(Started, x, y);
        s.touch(Moved, x, y + 90.);
        s.touch(Cancelled, x, y + 90.);
        assert_eq!(s.plan(), "git pull↵ 3[Ctrl+X Enter 600 мс ] ");
        // Длинный алгоритм движением по середине прокручивается.
        for _ in 0..7 {
            s.tap("add-Clip");
        }
        let long = s.plan();
        s.editor(|e| e.update(macro_editor::Action::Top).unwrap());
        let (x, y) = s.place("row-0");
        s.touch(Started, x + 60., y);
        s.touch(Moved, x + 60., y + 20.);
        s.touch(Moved, x + 60., y + 70.);
        // Палец остановился перед отпусканием, поэтому список не катится дальше.
        std::thread::sleep(Duration::from_millis(150));
        s.touch(Moved, x + 60., y + 70.);
        s.touch(Ended, x + 60., y + 70.);
        assert_eq!(s.plan(), long);
        for _ in 0..7 {
            s.editor(|e| e.update(macro_editor::Action::Remove(e.rows.len() - 1)).unwrap());
        }
        s.draw();
        s.draw();
        assert_eq!(s.plan(), "git pull↵ 3[Ctrl+X Enter 600 мс ] ");
        s.tap("mode-loop");
        assert_eq!(s.editor(|e| e.button().mode), Mode::Loop);
        s.tap("row-remove-2");
        s.tap("row-1");
        s.shot("9-ready");
        s.tap("done");
        s.tap("back");
        assert_eq!(s.editor(|e| e.sheet), Sheet::Leave);
        s.shot("10-leave");
        s.tap("no");
        let names = s.editor(|e| e.book.items.iter().map(|b| b.name.clone()).collect::<Vec<_>>());
        assert_eq!(names, ["Обновить всё", "Ctrl+C", "Вниз", "Опрос"]);
        assert!(s.editor(|e| e.page == macro_editor::Page::List));
    });
}

/// Нажимает элемент страницы обновления.
fn tap_news(s: &mut Screen, selector: &str) {
    let (x, y) = news_view::probe(|ui, d, at| {
        let r = ui.bounds(ui.query(d, selector).unwrap_or_else(|| panic!("нет {selector}"))).unwrap();
        (at.x.as_f32() + r.x + r.w / 2., at.y.as_f32() + r.y + r.h / 2.)
    })
    .expect("страница открыта");
    assert!((0. ..360.).contains(&x) && (0. ..760.).contains(&y), "{selector} за экраном: {x} {y}");
    s.touch(Started, x, y);
    s.touch(Ended, x, y);
    for (act, on) in news_view::ASKED.with(|a| std::mem::take(&mut *a.borrow_mut())) {
        on(act, s.w, s.cx);
    }
    s.draw();
}
fn news_has(selector: &str) -> bool {
    news_view::probe(|ui, d, _| ui.query(d, selector).and_then(|e| ui.bounds(e)).is_some_and(|r| r.h > 0.)).unwrap_or(false)
}

/// Список изменений и состояние обновления общие на все тесты.
static NEWS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn update_page_shows_every_step() {
    use crate::update::{pretend, pretend_log, Step};
    let _one = NEWS.lock().unwrap_or_else(|e| e.into_inner());
    pretend_log();
    screen(|s| {
        pretend(Step::Found, true);
        pages::open(&s.core, pages::PageKind::Settings);
        s.draw();
        s.shot("u0-settings");
        assert!(!news_has(".hero"), "документ живёт только на своей странице");
        pages::open(&s.core, pages::PageKind::Update);
        for (name, step, news, button) in [
            ("u1-latest", Step::Latest, false, "#check"),
            ("u2-found", Step::Found, true, "#load"),
            ("u3-loading", Step::Loading(25 << 20), true, "#stop"),
            ("u4-ready", Step::Ready, true, "#install"),
            ("u5-failed", Step::Failed("Нет связи с GitHub. Проверьте интернет".into()), false, "#check"),
        ] {
            pretend(step, news);
            s.draw();
            s.draw();
            s.shot(name);
            let shown: Vec<_> = ["#check", "#load", "#stop", "#install"].into_iter().filter(|b| news_has(b)).collect();
            assert_eq!(shown, [button], "{name}");
        }
        // С adb рядом есть установка без вопроса Android.
        crate::update::pretend_dsu(true);
        pretend(Step::Ready, true);
        (0..2).for_each(|_| s.draw());
        s.shot("u4-dsu");
        assert!(news_has("#dsu") && news_has("#install"));
        pretend(Step::Installing, true);
        (0..2).for_each(|_| s.draw());
        s.shot("u4-installing");
        assert!(!["#check", "#load", "#stop", "#install", "#dsu"].into_iter().any(news_has));
        crate::update::pretend_dsu(false);
        pretend(Step::Found, true);
        s.draw();
        assert!(news_has("img.face"), "аватарки вшиты");
        assert!(news_has(".person") && news_has(".commit") && !news_has(".oldbody"));
        // Перевод меняет описания и коммиты, а подписи страницы остаются.
        let text = |sel: &str| news_view::probe(|ui, d, _| ui.text(ui.query(d, sel).unwrap())).flatten().unwrap();
        let speak = |s: &mut Screen, lang: usize| {
            tap_news(s, "#translate");
            assert!(news_has(".langs"));
            s.shot("u2-langs");
            tap_news(s, &format!(".lang:nth-child({lang})"));
            for _ in 0..12 {
                s.draw();
            }
            assert!(!news_has(".langs"));
        };
        let before = (text(".note"), text(".commit"), text("#load"));
        speak(s, 2);
        assert!(text(".note").contains("Arch programs find sites") && text(".commit").contains("[en] Шим: DNS") && text("#load") == before.2);
        tap_news(s, "#translate");
        s.draw();
        assert_eq!((text(".note"), text(".commit")), (before.0.clone(), before.1.clone()));
        speak(s, 12);
        s.shot("u2-chinese");
        assert!(text(".note").contains("终端上方的小部件 Arch programs"));
        tap_news(s, "#translate");
        // Лимит исчерпан: страница говорит об этом и остаётся читаемой.
        speak(s, 9);
        s.shot("u2-limit");
        assert!(news_has(".trouble") && text(".note") == before.0);
        tap_news(s, "#translate");
        s.draw();
        assert!(!news_has(".trouble") && text(".note") == before.0);
        // Прошлая сборка раскрывается, страница листается.
        let end = |s: &mut Screen| {
            let e = gpui::ScrollEvent { position: point(px(180.), px(500.)), delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-9000.))), ..Default::default() };
            s.w.dispatch_event(PlatformInput::Scroll(e), s.cx);
            for _ in 0..40 {
                std::thread::sleep(Duration::from_millis(16));
                s.draw();
            }
        };
        end(s);
        s.shot("u2-end");
        // Список прошлых сборок растёт с каждым выпуском, поэтому верхняя строка ставится на середину экрана.
        for middle in [false, true] {
            news_view::probe(|ui, d, _| {
                let y = if middle { ui.bounds(ui.query(d, ".oldhead").unwrap()).unwrap().y - 300. } else { 0. };
                ui.set_scroll(ui.query(d, ".page").unwrap(), 0., y)
            });
            (0..2).for_each(|_| s.draw());
        }
        tap_news(s, ".oldhead");
        assert!(news_has(".oldbody"));
        for _ in 0..15 {
            std::thread::sleep(Duration::from_millis(16));
            s.draw();
        }
        s.shot("u2-open");
        end(s);
        let before = lock(&s.core).ui.updates;
        tap_news(s, "#auto");
        assert!(lock(&s.core).ui.updates != before);
        s.root(|root, _| root.dark = false);
        news_view::probe(|ui, d, _| ui.set_scroll(ui.query(d, ".page").unwrap(), 0., 0.));
        s.draw();
        s.draw();
        s.shot("u2-light");
        tap_news(s, "#translate");
        s.shot("u8-light-langs");
        tap_news(s, "#translate");
        end(s);
        s.shot("u8-light-end");
        news_view::probe(|ui, d, _| ui.set_scroll(ui.query(d, ".page").unwrap(), 0., 0.));
        s.draw();
        s.draw();
        tap_news(s, "#back");
        assert!(lock(&s.core).pages.kind != Some(pages::PageKind::Update));
        pretend(Step::Idle, false);
    });
}

#[test]
fn a_new_build_is_offered_once() {
    let _one = NEWS.lock().unwrap_or_else(|e| e.into_inner());
    crate::update::pretend_log();
    let offer = |s: &Screen| lock(&s.core).offer = Some(crate::update::sample());
    let open = |_: &Screen| news_has("#update");
    screen(move |s| {
        // Страницу не перекрывает, ждёт терминала.
        offer(s);
        pages::open(&s.core, pages::PageKind::Settings);
        s.draw();
        assert!(!open(s));
        lock(&s.core).pages.kind = None;
        s.draw();
        s.draw();
        s.shot("u6-offer");
        assert!(open(s) && !news_has("#back"));
        tap_news(s, "#later");
        s.draw();
        assert!(!open(s) && lock(&s.core).ui.skipped_build == 0);
        offer(s);
        s.draw();
        s.draw();
        tap_news(s, "#skip");
        s.draw();
        assert!(!open(s) && lock(&s.core).ui.skipped_build == 9056);
        crate::i18n::set(crate::i18n::Lang::En);
        offer(s);
        s.draw();
        s.draw();
        s.shot("u7-offer-en");
        s.root(|root, _| root.dark = false);
        s.draw();
        s.draw();
        s.shot("u8-light-offer");
        crate::i18n::set(crate::i18n::Lang::Ru);
    });
}

#[test]
fn settings_speak_two_languages_and_are_searched_in_both() {
    screen(|s| {
        pages::open(&s.core, pages::PageKind::Settings);
        s.draw();
        s.shot("s1-settings");
        // Поиск уезжает вверх вместе со списком и возвращается, когда список снова в начале.
        let top = s.place("page-search").1;
        let roll = |s: &mut Screen, y: f32| {
            let delta = gpui::ScrollDelta::Pixels(point(px(0.), px(y)));
            let e = gpui::ScrollEvent { position: point(px(180.), px(500.)), delta, ..Default::default() };
            s.w.dispatch_event(PlatformInput::Scroll(e), s.cx);
            s.draw();
            s.place("page-search").1
        };
        assert_eq!(roll(s, -200.), top - 200.);
        s.shot("s1-scrolled");
        let button = |on: bool| PLACES.with(|p| assert_eq!(p.borrow().contains_key("page-find"), on));
        button(true);
        roll(s, -9000.);
        s.shot("s1-end");
        assert_eq!(roll(s, 9000.), top);
        button(false);
        // Кнопка с лупой листает вверх и сразу открывает ввод.
        roll(s, -300.);
        s.tap("page-find");
        assert!(lock(&s.core).pages.field_focused && s.place("page-search").1 < top, "листается не рывком");
        std::thread::sleep(Duration::from_millis(230));
        s.draw();
        s.draw();
        assert_eq!(s.place("page-search").1, top);
        button(false);
        lock(&s.core).pages.field = "шрифт".into();
        s.draw();
        s.shot("s2-search");
        // Крестик вровень с набранным и стирает его.
        assert!((s.place("page-field-clear").1 - s.place("page-field").1).abs() < 0.6);
        s.tap("page-field-clear");
        assert!(lock(&s.core).pages.field.is_empty());
        {
            // Без `pages::open`: оно искало бы отладку на настоящем телефоне.
            let mut c = lock(&s.core);
            (c.pages.kind, c.pages.no_adb) = (Some(pages::PageKind::Adb), true);
        }
        s.draw();
        s.shot("s6-adb");
        {
            let mut c = lock(&s.core);
            c.pages.no_adb = false;
            c.pages.apks = ["God-Termux-59.apk · 59 МБ", "f-droid.apk · 12 МБ"].map(|n| ("/x.apk".to_string(), n.to_string())).into();
        }
        s.draw();
        let e = gpui::ScrollEvent { position: point(px(180.), px(500.)), delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-9000.))), ..Default::default() };
        s.w.dispatch_event(PlatformInput::Scroll(e), s.cx);
        s.draw();
        s.shot("s6-apks");
        s.root(|r, _| r.page_scroll.set_offset(Default::default()));
        lock(&s.core).pages.kind = Some(pages::PageKind::Settings);
        i18n::set(i18n::Lang::En);
        s.draw();
        s.shot("s3-english");
        lock(&s.core).pages.field.clear();
        s.draw();
        s.shot("s4-english");
        pages::close(&s.core);
        lock(&s.core).editor = Some(macro_editor::Editor::new(book(), false));
        s.draw();
        s.tap("macro-3");
        s.shot("s5-macro");
    });
}

/// Поле ввода на всю панель: касание ставит курсор, долгое нажатие выделяет, строку листает палец.
#[test]
fn text_page_works_like_an_android_field() {
    screen(|s| {
        let core = s.core.clone();
        let sel = || lock(&core).text_sel;
        s.root(|r, cx| r.handle(UiCommand::SetToolbarPage(ToolbarPage::TextInput), cx));
        s.draw();
        s.shot("t0-empty");
        assert!(lock(&core).route == Route::TextInput);
        let height = 37.5 * s.root(|r, _| r.props().extra_keys.len().max(1)) as f32;
        let y = 760. - height / 2.;
        let text = "git commit привет";
        lock(&core).ime_event(split_test::draft(text));
        s.draw();
        s.shot("t1-text");
        assert_eq!(sel(), (text.len(), text.len()));
        s.touch(Started, 10., y);
        s.touch(Ended, 10., y);
        assert_eq!(sel(), (0, 0), "касание у края");
        s.touch(Started, 350., y);
        s.touch(Ended, 350., y);
        assert_eq!(sel(), (text.len(), text.len()), "касание за текстом");
        s.hold(Started, 60., 60., y);
        assert_eq!(sel(), (4, 10), "слово под пальцем");
        s.shot("t2-word");
        s.hold(Moved, 60., 350., y);
        assert_eq!(sel(), (4, text.len()), "выделение тянется");
        s.hold(Ended, 60., 350., y);
        assert!(lock(&core).text_menu);
        s.shot("t3-more");
        // Правка закрывает меню.
        let long = "echo ".repeat(20);
        lock(&core).ime_event(split_test::draft(&long));
        s.draw();
        assert!(!lock(&core).text_menu);
        s.shot("t4-long");
        s.touch(Started, 10., y);
        s.touch(Ended, 10., y);
        let (at, _) = sel();
        assert!(at > 20 && at < long.len(), "виден конец строки: {at}");
        // Палец вправо листает к началу, курсор остаётся на месте.
        s.touch(Started, 60., y);
        for x in [120., 200., 280., 350.] {
            s.touch(Moved, x, y);
        }
        s.touch(Ended, 350., y);
        assert_eq!(sel(), (at, at), "листание не ставит курсор");
        s.shot("t5-scrolled");
        s.touch(Started, 10., y);
        s.touch(Ended, 10., y);
        assert!(sel().0 < at, "{} {at}", sel().0);
    });
}

/// Список сеансов: порядок не меняется, крестик закрывает, занятый сеанс сначала спрашивает.
#[test]
fn sessions_are_closed_from_the_list_by_touch() {
    screen(|s| {
        let ids: Vec<u64> = {
            let mut c = lock(&s.core);
            for _ in 0..3 {
                c.sessions.add_session_inactive(24, 80, 100).unwrap();
            }
            for (i, one) in c.sessions.iter_mut().enumerate() {
                (one.running, one.shell_name) = (true, if i == 2 { "Arch" } else { "bash" }.into());
            }
            c.sessions.session_ids()
        };
        let places = |s: &Screen, ids: &[u64]| ids.iter().map(|id| s.place(&format!("session-close-{id}")).1).collect::<Vec<_>>();
        let state = |s: &Screen| {
            let c = lock(&s.core);
            (c.sessions.session_ids(), c.sessions.active().unwrap().id, c.panes.as_ref().unwrap().focused_session_id().unwrap())
        };
        s.root(|root, cx| root.handle(UiCommand::OpenDrawer, cx));
        s.draw();
        s.shot("s1-list");
        let rows = places(s, &ids);
        assert!(rows.windows(2).all(|y| y[1] - y[0] < 80.), "строки идут подряд и без лишнего: {rows:?}");

        // Выбор сеанса не переставляет список.
        s.root(|root, cx| root.handle(UiCommand::SelectSession(ids[3]), cx));
        s.root(|root, cx| root.handle(UiCommand::OpenDrawer, cx));
        s.draw();
        assert!(places(s, &ids).is_sorted());

        // Свободный закрывается сразу, список остаётся открытым, показан соседний.
        s.tap(&format!("session-close-{}", ids[3]));
        assert_eq!(state(s), (ids[..3].to_vec(), ids[2], ids[2]));
        assert!(s.root(|root, _| root.drawer_open));

        // В этом идёт программа.
        s.tap(&format!("session-close-{}", ids[2]));
        assert!(s.root(|root, _| root.modal == ModalState::ConfirmClose(ids[2])));
        s.draw();
        s.shot("s2-ask");
        s.tap("close-cancel");
        assert_eq!(state(s).0.len(), 3);
        s.tap(&format!("session-close-{}", ids[2]));
        s.draw();
        s.tap("close-now");
        assert_eq!(state(s), (ids[..2].to_vec(), ids[1], ids[1]));

        // Меню сеанса, который закрылся сам, не остаётся поверх экрана.
        s.root(|root, cx| root.handle(UiCommand::OpenSessionMenu(ids[0]), cx));
        lock(&s.core).close_session(ids[0]);
        s.draw();
        assert!(s.root(|root, _| root.modal == ModalState::None));
        assert_eq!(state(s), (vec![ids[1]], ids[1], ids[1]));
        s.shot("s3-one");
        assert!(PLACES.with(|p| !p.borrow().contains_key(&format!("session-close-{}", ids[1]))), "последний сеанс так не закрыть");
    });
}

/// Крестик панели закрывает её сеанс, а не прячет его. Фоновый сеанс на её место не встаёт.
#[test]
fn closing_a_pane_ends_its_session() {
    screen(|s| {
        let (first, second, third) = {
            let mut c = lock(&s.core);
            let second = c.sessions.add_session_inactive(24, 80, 100).unwrap();
            let third = c.sessions.add_session_inactive(24, 80, 100).unwrap();
            c.sessions.iter_mut().for_each(|one| one.running = true);
            c.panes.as_mut().unwrap().split(0, SplitOrientation::Vertical, second).unwrap();
            (c.sessions.active().unwrap().id, second, third)
        };
        s.draw();
        s.root(|root, cx| root.handle(UiCommand::AskClosePane(0), cx));
        s.draw();
        let c = lock(&s.core);
        assert_eq!(c.sessions.session_ids(), [second, third]);
        assert_eq!((c.panes.as_ref().unwrap().count(), c.sessions.active().unwrap().id), (1, second));
        assert_ne!(first, second);
    });
}

/// Полоска виджетов: касание раскрывает карточку, закрыть её можно касанием мимо, повторно и «Назад».
#[test]
fn widget_cards_open_and_close() {
    screen(|s| {
        let at = |id: &str| {
            widget_view::probe(|ui, d, at| {
                let r = ui.find(d, id).and_then(|e| ui.bounds(e)).unwrap_or_else(|| panic!("нет {id}"));
                (at.x.as_f32() + r.x + r.w / 2., at.y.as_f32() + r.y + r.h / 2.)
            })
        };
        let shown = |id: &str| widget_view::probe(|ui, d, _| ui.find(d, id).is_some());
        let tap = |s: &mut Screen, (x, y): (f32, f32)| {
            s.touch(Started, x, y);
            s.touch(Ended, x, y);
            s.draw();
            s.draw();
        };
        s.draw();
        assert!(!widget_view::is_open() && widget_view::with(|_| ()).is_none(), "без мода документа нет");
        s.shot("w0-off");

        let mut data = widgets::test::Filled::new();
        widgets::set_enabled(true);
        data.refresh();
        let memory = || prof::parse_rollup(&std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default()).map_or(0, |kb| kb[0]);
        let (before, start) = (memory(), Instant::now());
        s.draw();
        println!("первый кадр полоски {:?}", start.elapsed());
        s.draw();
        println!("полоска занимает {} КБ", memory().saturating_sub(before));
        let mut time = Duration::ZERO;
        for i in 0..20 {
            data.write("tick", &[("text", &i.to_string())]);
            data.refresh_files();
            let start = Instant::now();
            s.draw();
            time += start.elapsed();
        }
        let start = Instant::now();
        (0..20).for_each(|_| s.draw());
        println!("кадр с новым числом {:?}, без изменений {:?}", time / 20, start.elapsed() / 20);
        data.remove("tick");
        data.refresh();
        s.draw();
        s.shot("w1-strip");
        assert!(shown("chip-mem") && shown("chip-clock") && !shown("card-mem"));
        assert!(at("chip-mem").0 < at("chip-cpu").0 && at("chip-cpu").0 < at("chip-storage").0 && at("chip-storage").0 < at("chip-net").0 && at("chip-net").0 < at("chip-clock").0);
        let still = widget_view::with(|s| s.view.ui.stats().laid);
        (0..5).for_each(|_| s.draw());
        assert_eq!(widget_view::with(|s| s.view.ui.stats().laid), still, "без новых чисел полоска не раскладывается");

        for (i, name) in ["mem", "cpu", "net", "clock", "storage"].iter().enumerate() {
            tap(s, at(&format!("chip-{name}")));
            data.refresh();
            s.draw();
            s.shot(&format!("w{}-{name}", i + 2));
            assert!(shown(&format!("card-{name}")), "{name}");
            match i {
                0 => tap(s, at("chip-mem")),
                1 => tap(s, (180., 700.)),
                2 => assert!(s.root(|r, cx| r.back(cx))),
                _ => assert!(widget_view::close()),
            }
            s.draw();
            s.draw();
            assert!(!shown(&format!("card-{name}")) && !widget_view::is_open(), "{name} закрыт");
        }

        // Свой виджет: карточка с кнопкой и таблицей, открывает её команда из терминала.
        data.write("build", &[("text", "73 %"), ("progress", "73"), ("color", "#30a46c"), ("title", "Сборка ядра"), ("body", "Осталось 4 минуты\nфайл 812 из 1104"),
            ("rows", "Ошибок=0\nПредупреждений=12"), ("history", "3 5 8 4 9 6 7 12 10 8"), ("buttons", "Остановить=true\nЖурнал=true")]);
        data.write("mail", &[("label", ""), ("text", "3 письма")]);
        data.ask("build");
        data.refresh();
        (0..3).for_each(|_| s.draw());
        s.shot("w7-own");
        assert!(shown("card-build"));
        widget_view::close();
        s.draw();
        // Не поместились: полоска листается, часы остаются на месте.
        let (x, clock) = (at("chip-build").0, at("chip-clock"));
        let y = clock.1;
        s.touch(Started, 200., y);
        for i in 1..10 {
            s.touch(Moved, 200. - 20. * i as f32, y);
        }
        std::thread::sleep(Duration::from_millis(150));
        s.touch(Moved, 20., y);
        s.touch(Ended, 20., y);
        s.draw();
        s.shot("w7-scrolled");
        assert!(at("chip-build").0 < x - 30. && at("chip-clock") == clock && !widget_view::is_open());

        // Своя полоска: часы слева, выше и другого цвета. Карточка раскрывается под ней.
        data.design("panel.css", "body, body.dark { --height: 40px; --bar: #1b2a41; } .own { flex: 1; }");
        data.design("panel.html", "<html><head><link rel=\"stylesheet\" href=\"default.css\"><link rel=\"stylesheet\" href=\"panel.css\"></head>\
            <body data-model=\"app\" data-class-dark=\"dark\"><div class=\"bar\"><include src=\"clock/chip.html\"/><div class=\"own\"></div><include src=\"storage/chip.html\"/></div>\
            <include src=\"*/card.html\"/></body></html>");
        data.ask("storage");
        data.refresh();
        (0..3).for_each(|_| s.draw());
        s.shot("w8-own-strip");
        assert!(at("chip-clock").0 < 60. && at("chip-storage").0 > 200. && !shown("chip-mem") && shown("card-storage"));
        assert_eq!(widget_view::place(px(10.)), (px(10.), px(50.)));
        widget_view::close();
        data.design("panel.html", "<html><body><div></body></html>");
        data.refresh();
        (0..2).for_each(|_| s.draw());
        s.shot("w8-broken-strip");
        assert!(shown("chip-mem") && at("chip-clock").0 > 200.);
        std::fs::remove_file(data.designs().join("panel.html")).unwrap();
        std::fs::remove_file(data.designs().join("panel.css")).unwrap();
        data.refresh();
        s.draw();

        // Строка состояния выключена: полоска на её месте, значки по обе стороны от камеры.
        crate::jni_bridge::set_camera_px(Some([330, 390, 90]));
        s.root(|r, cx| r.handle(UiCommand::ToggleStatusBar, cx));
        s.draw();
        data.ask("storage");
        data.refresh();
        (0..3).for_each(|_| s.draw());
        s.shot("w8-camera");
        assert_eq!(widget_view::place(px(45.)), (px(0.), px(45.)));
        assert!(at("chip-cpu").0 < 161. && at("chip-storage").0 > 199. && at("chip-storage").0 < at("chip-net").0 && at("chip-net").0 < at("chip-clock").0);
        assert!(at("chip-clock").0 < 360. && shown("card-storage"));
        widget_view::close();
        // Камера в углу, потом своя полоска без места для камеры: она остаётся ниже.
        crate::jni_bridge::set_camera_px(Some([20, 80, 90]));
        s.draw();
        data.refresh();
        (0..2).for_each(|_| s.draw());
        s.shot("w8-camera-corner");
        assert!(at("chip-mem").0 > 44. && at("chip-clock").0 < 360.);
        data.design("panel.html", "<html><body data-model=\"app\"><include src=\"*/chip.html\"/></body></html>");
        data.refresh();
        s.draw();
        assert_eq!(widget_view::place(px(45.)).0, px(45.));
        std::fs::remove_file(data.designs().join("panel.html")).unwrap();
        s.root(|r, cx| r.handle(UiCommand::ToggleStatusBar, cx));
        s.draw();
        data.refresh();
        s.draw();
        assert_eq!(widget_view::place(px(45.)), (px(45.), px(73.)));

        s.root(|r, _| r.dark = false);
        data.ask("cpu");
        data.refresh();
        (0..3).for_each(|_| s.draw());
        s.shot("w8-light");
        // Настройки закрывают полоску и отпускают плитки.
        pages::open(&s.core, pages::PageKind::Widgets);
        s.draw();
        s.shot("w9-settings");
        {
            let mut c = s.core.lock().unwrap();
            c.pages.folder = Some(format!("{}/my project", crate::paths::paths().home));
            c.pages.output = "$ widget docs ~\n~/AGENTS.md\n~/docs/god-terminal\n".into();
        }
        for (down, name) in [(560., "w10-settings-docs"), (5000., "w11-settings-end")] {
            let e = gpui::ScrollEvent { position: point(px(180.), px(500.)), delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-down))), ..Default::default() };
            s.w.dispatch_event(PlatformInput::Scroll(e), s.cx);
            s.draw();
            s.shot(name);
        }
        assert!(!widget_view::is_open() && widget_view::with(|s| s.view.tiles.is_empty()).unwrap());
        lock(&s.core).pages.kind = None;
        widgets::set_enabled(false);
        s.draw();
        assert!(widget_view::with(|_| ()).is_none());
    });
}

/// Закрытая клавиатура открывается касанием и в программе, которая сама следит за мышью.
#[test]
fn a_tap_brings_the_keyboard_back() {
    screen(|s| {
        // Каждый раз новая точка: два касания подряд в одну были бы двойным, оно выделяет слово.
        for (y, own, mouse) in [(200., false, false), (300., true, false), (400., false, true), (500., true, true)] {
            lock(&s.core).sessions.active_mut().unwrap().feed(if mouse { b"\x1b[?1000h\x1b[?1006h" } else { b"\x1b[?1000l" });
            s.root(|r, _| { r.own_keyboard = own; r.set_keyboard(true) });
            s.draw();
            s.root(|r, _| r.set_keyboard(false));
            s.draw();
            s.touch(Started, 180., y);
            s.touch(Ended, 180., y);
            assert!(s.root(|r, _| r.keyboard_shown) && softkeys::shown() == own, "своя: {own}, мышь: {mouse}");
        }
        // Клавиатуру Android закрыли жестом: кнопка должна открыть её с первого раза.
        s.root(|r, cx| {
            softkeys::show(false);
            r.own_keyboard = false;
            r.set_keyboard(true);
            r.android_keyboard(true);
            r.android_keyboard(false);
            assert!(!r.keyboard_shown);
            r.handle(UiCommand::ToggleKeyboard, cx);
            assert!(r.keyboard_shown);
        });
    });
}

/// Каталог, установленный мод, который просит обновления, и страница, которую нарисовал он сам.
#[test]
fn mods_come_from_the_catalogue_and_draw_their_pages() {
    screen(|s| {
        let about = |name: &str, version: u64, title: &str, text: &str| {
            format!(r#""name": "{name}", "version": {version}, "icon": "@", "title": {{"ru": "{title}", "en": "{title}"}}, "about": "{text}""#)
        };
        let offer = |about: String| format!(r#"{{{about}, "files": {{"any": {{"url": "v2/x.tar.gz", "size": 250000, "sha256": "{}"}}}}}}"#, "0".repeat(64));
        let browser = |version| about("browser", version, "Терминал в браузере", "Вкладки, клавиши и макросы на странице, открытой на этом телефоне или на компьютере");
        let clock = about("clock", 1, "Часы", "Ещё один мод из каталога");
        let cards = r#"[[
            {"is": "title", "text": "Адрес"}, {"is": "code", "text": "http://127.0.0.1:23456/"},
            {"is": "title", "text": "Ключ"}, {"is": "code", "text": "abcd-efgh-2345"},
            {"is": "text", "text": "С ключом можно выполнить любую команду от вашего имени."},
            {"is": "button", "id": "open", "text": "Открыть на этом телефоне", "main": true},
            {"is": "button", "id": "copy", "text": "Скопировать ссылку с ключом"},
            {"is": "text", "text": "Открыто страниц: 1", "tone": "ok"}
        ], [{"is": "switch", "id": "wifi", "text": "Доступ по Wi‑Fi", "about": "Страницу смогут открыть устройства из той же сети", "on": false}]]"#;
        {
            let mut c = lock(&s.core);
            let manifest = format!(r#"{{{}, "run": ["bin/browser"]}}"#, browser(1));
            c.mod_host.pretend(&manifest, cards, &format!(r#"{{"mods": [{}, {}]}}"#, offer(browser(2)), offer(clock)));
            c.ui.mods.insert("browser".into());
        }
        pages::open(&s.core, pages::PageKind::Mods);
        s.draw();
        s.shot("b1-mods");
        let view = { let c = lock(&s.core); c.mod_host.view(&c.ui) };
        assert_eq!((view.installed.len(), view.offers.len(), view.installed[0].update), (1, 1, Some(250000)));
        {
            let mut c = lock(&s.core);
            c.ui.mod_repos.push(mods::Repo { at: "https://friend.github.io/mods/".into(), on: false });
        }
        pages::handle(&s.core, pages::PageCmd::OpenMod(pages::PageKind::Repos));
        s.draw();
        s.shot("b4-repos");
        lock(&s.core).pages.set_field("nonsense".into());
        pages::handle(&s.core, pages::PageCmd::RepoAdd);
        assert!(!lock(&s.core).pages.output.is_empty());
        lock(&s.core).pages.set_field("someone/else".into());
        pages::handle(&s.core, pages::PageCmd::RepoAdd);
        assert_eq!(lock(&s.core).ui.mod_repos.len(), 3);
        pages::handle(&s.core, pages::PageCmd::RepoDrop("https://someone.github.io/else/".into()));
        assert_eq!(lock(&s.core).ui.mod_repos.len(), 2);
        pages::close(&s.core);
        pages::handle(&s.core, pages::PageCmd::ModOpen("browser".into()));
        s.draw();
        s.shot("b2-mod");
        pages::handle(&s.core, pages::PageCmd::ModDrop("browser".into()));
        s.root(|r, _| r.dark = false);
        s.draw();
        let e = gpui::ScrollEvent { position: point(px(180.), px(500.)), delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-5000.))), ..Default::default() };
        s.w.dispatch_event(PlatformInput::Scroll(e), s.cx);
        s.draw();
        s.shot("b3-delete");
        // Назад: к списку модов, потом в настройки.
        pages::close(&s.core);
        assert_eq!(lock(&s.core).pages.kind, Some(pages::PageKind::Mods));
        pages::close(&s.core);
        assert_eq!(lock(&s.core).pages.kind, Some(pages::PageKind::Settings));
    });
}

/// Картинки для README каталога модов, на двух языках.
#[test]
fn mods_pictures() {
    screen(|s| {
        let about = r#""name": "browser", "version": 1, "icon": "@", "title": {"ru": "Терминал в браузере", "en": "Terminal in a browser"},
            "about": {"ru": "Вкладки, клавиши и макросы на странице, открытой на этом телефоне или на компьютере", "en": "Tabs, keys and macros on a page opened on this phone or on a computer"}"#;
        let cards = r#"[[
            {"is": "title", "text": {"ru": "Адрес", "en": "Address"}}, {"is": "code", "text": "http://127.0.0.1:23456/"},
            {"is": "title", "text": {"ru": "Ключ", "en": "Key"}}, {"is": "code", "text": "abcd-efgh-2345"},
            {"is": "text", "text": {"ru": "С ключом можно выполнить любую команду от вашего имени. Никому его не отправляйте.", "en": "With the key anyone can run any command as you. Do not send it to anyone."}},
            {"is": "button", "id": "open", "text": {"ru": "Открыть на этом телефоне", "en": "Open on this phone"}, "main": true},
            {"is": "button", "id": "copy", "text": {"ru": "Скопировать ссылку с ключом", "en": "Copy the link with the key"}},
            {"is": "button", "id": "renew", "text": {"ru": "Новый адрес и ключ", "en": "New address and key"}},
            {"is": "text", "text": {"ru": "Новый ключ отключает все открытые страницы.", "en": "A new key disconnects all open pages."}}
        ], [{"is": "switch", "id": "wifi", "on": false, "text": {"ru": "Доступ по Wi‑Fi", "en": "Access over Wi‑Fi"}, "about": {"ru": "Страницу смогут открыть устройства из той же сети", "en": "Devices on the same network can open the page"}}]]"#;
        {
            let mut c = lock(&s.core);
            c.mod_host.pretend(&format!(r#"{{{about}, "run": ["bin/browser"]}}"#), cards, r#"{"mods": []}"#);
            c.ui.mods.insert("browser".into());
            c.ui.mod_repos.push(mods::Repo { at: "https://owner.github.io/mods/".into(), on: false });
        }
        for (lang, end) in [(i18n::Lang::En, ""), (i18n::Lang::Ru, "-ru")] {
            i18n::set(lang);
            pages::open(&s.core, pages::PageKind::Mods);
            s.draw();
            s.shot(&format!("mods-list{end}"));
            pages::handle(&s.core, pages::PageCmd::ModOpen("browser".into()));
            s.draw();
            s.shot(&format!("mods-page{end}"));
            pages::open(&s.core, pages::PageKind::Repos);
            s.draw();
            s.shot(&format!("mods-repos{end}"));
        }
    });
}

/// Раскрывать нечего: касание выполняет команду виджета в новой вкладке.
#[test]
fn widget_tap_runs_its_command() {
    screen_then(
        |s| {
            let mut data = widgets::test::Filled::new();
            widgets::set_enabled(true);
            data.write("mail", &[("text", "3"), ("tap", "echo письма")]);
            for name in ["mem", "cpu", "storage", "net"] {
                data.hide(name);
            }
            data.refresh();
            s.draw();
            s.draw();
            let (x, y) = widget_view::probe(|ui, d, at| {
                assert!(ui.find(d, "chip-cpu").is_none());
                let r = ui.bounds(ui.find(d, "chip-mail").unwrap()).unwrap();
                (at.x.as_f32() + r.x + 10., at.y.as_f32() + r.y + 10.)
            });
            s.touch(Started, x, y);
            s.touch(Ended, x, y);
            assert!(!widget_view::is_open());
            widgets::set_enabled(false);
        },
        |_, _, core| assert_eq!(lock(&core).sessions.len(), 2),
    );
}

/// Картинки для README на русском и английском: `./readme-shots.sh`. В терминале настоящий вывод программ.
#[test]
#[ignore = "снимает картинки для README"]
fn readme_pictures() {
    use softkeys::Tab;
    const W: f32 = 393.;
    const H: f32 = 820.;
    /// Команда с её выводом, снятым через настоящий pty нужного размера.
    fn run(s: &Screen, id: u64, name: &str, command: &str) {
        let full = name.is_empty();
        let mut c = lock(&s.core);
        let session = c.sessions.by_id_mut(id).unwrap();
        session.running = true;
        let (rows, cols) = session.parser.screen().size();
        if !full {
            session.feed(format!("\x1b[1;34m~/god-termux\x1b[0m $ {name}\r\n").as_bytes());
        }
        let limit = if full { "timeout -s KILL 2 " } else { "" };
        let line = format!("stty rows {rows} cols {cols}; {limit}{}", command.replace("WIDTH", &(cols - 10).to_string()));
        let out = std::process::Command::new("script").args(["-qec", &line, "/dev/null"]).env("TERM", "xterm-256color").env("COLUMNS", cols.to_string())
            .stdin(std::process::Stdio::null()).output().unwrap();
        assert!(!out.stdout.is_empty(), "{command}");
        session.feed(&out.stdout);
    }
    fn prompt(s: &Screen, id: u64, typed: &str) {
        lock(&s.core).sessions.by_id_mut(id).unwrap().feed(format!("\x1b[1;34m~/god-termux\x1b[0m $ {typed}").as_bytes());
    }
    const TO_EN: &str = "System Upgrade";
    const TO_RU: &str = "Как обновить систему";
    const VIM: &str = "vim -u NONE -i NONE -n -R -c 'syntax on' -c 'set nu nowrap bg=dark laststatus=2 ruler' ../god/fhs-rs/src/fhsmap.rs";
    const LS: &str = "ls --color=always -C ../god";
    const LOG: &str = "git --no-pager log -9 --color=always --format='%C(yellow)%h%C(reset) %<(WIDTH,trunc)%s' fe6dd1d7";
    for english in [false, true] {
        let lang = if english { "en" } else { "ru" };
        let start = move |s: &mut Screen| -> u64 {
            i18n::set(if english { i18n::Lang::En } else { i18n::Lang::Ru });
            if english {
                let mut c = lock(&s.core);
                let mut book = book();
                for (b, name) in book.items.iter_mut().zip(["Update all", "Ctrl+C", "Down", "Poll"]) {
                    b.name = name.into();
                }
                c.config.macros = book.into();
            }
            if (softkeys::language() == "en") != english {
                layouts::remember(lang);
            }
            let id = lock(&s.core).sessions.active().unwrap().id;
            lock(&s.core).sessions.active_mut().unwrap().running = true;
            id
        };
        // Боком: две панели рядом, над ними виджеты.
        screen_sized(850., 410., move |s| {
            let left = start(s);
            let right = {
                let mut c = lock(&s.core);
                let id = c.sessions.add_session_inactive(24, 80, 100).unwrap();
                c.sessions.by_id_mut(id).unwrap().running = true;
                let pane = c.panes.as_ref().unwrap().focused_id();
                c.panes.as_mut().unwrap().split(pane, SplitOrientation::Horizontal, id).unwrap();
                id
            };
            let mut data = widgets::test::Filled::new();
            widgets::set_enabled(true);
            s.root(|r, _| r.page = ToolbarPage::ExtraKeys);
            data.refresh();
            (0..3).for_each(|_| s.draw());
            run(s, left, "", VIM);
            run(s, right, "ls god", LS);
            run(s, right, "git log", LOG);
            prompt(s, right, "");
            (0..2).for_each(|_| s.draw());
            s.shot(&format!("panes-{lang}"));
            widgets::set_enabled(false);
        }, |_, _, _| {});
        // Клавиатура с панелькой, калькулятор, перевод и правка строки.
        screen_sized(W, H, move |s| {
            let id = start(s);
            s.root(|r, _| { (r.toolbar_visible, r.own_keyboard) = (false, true); r.set_keyboard(true) });
            (0..2).for_each(|_| s.draw());
            run(s, id, "ls god", LS);
            run(s, id, "git log", LOG);
            prompt(s, id, "");
            let tap = |name: &str| {
                for phase in [Started, Ended] {
                    assert!(softkeys::touch(&TouchEvent { id: TouchId(9), phase, position: softkeys::spot(name), ..Default::default() }), "{name}");
                }
            };
            for _ in 0..3 {
                if softkeys::language() != lang {
                    tap("язык");
                }
                s.draw();
            }
            assert_eq!(softkeys::language(), lang);
            s.shot(&format!("keyboard-{lang}"));
            s.tap("softdock-calc");
            s.draw();
            ["2", "5", "6", "×", "1", "0", "2", "4", "+", "√", "8", "1"].iter().for_each(|k| { s.tap(&format!("calc-{k}")); });
            s.draw();
            s.shot(&format!("calculator-{lang}"));
            s.tap("softdock-translate");
            s.draw();
            {
                // Ответ настоящий, получен от MyMemory заранее: тесты в сеть не ходят.
                let (text, done) = if english { ("How to update the system", TO_RU) } else { ("Как обновить систему", TO_EN) };
                let mut c = lock(&s.core);
                c.talk.text = text.into();
                c.talk.sel = (text.len(), text.len());
                c.talk.state = talk::State::Done(done.into());
                if english {
                    c.ui.translate_to = "ru".into();
                }
            }
            s.draw();
            s.shot(&format!("translator-{lang}"));
            s.root(|r, cx| r.handle(UiCommand::KeysPanel(Some(Tab::Text)), cx));
            s.draw();
            {
                let mut c = lock(&s.core);
                c.text_buf = "git commit -m release".into();
                c.text_sel = (0, 0);
            }
            s.draw();
            let (_, y) = s.place("softdock-line");
            s.hold(Started, 60., 60., y);
            s.hold(Ended, 60., 60., y);
            s.root(|r, _| (r.glass_keys, r.dark) = (false, false));
            s.draw();
            s.shot(&format!("text-{lang}"));
            s.root(|r, _| r.set_keyboard(false));
            s.draw();
        }, |_, _, _| {});
        // Макрос из блоков, свой виджет и настройки.
        screen_sized(W, H, move |s| {
            start(s);
            let mut book = book();
            if english {
                book.items[3].name = "Poll".into();
            }
            lock(&s.core).editor = Some(macro_editor::Editor::new(book, false));
            s.draw();
            s.tap("macro-3");
            s.shot(&format!("macros-{lang}"));
        }, |_, _, _| {});
        screen_sized(W, H, move |s| {
            let id = start(s);
            let mut data = widgets::test::Filled::new();
            widgets::set_enabled(true);
            s.draw();
            run(s, id, "ls god", LS);
            run(s, id, "git log", LOG);
            prompt(s, id, "");
            let own: [(&str, &str); 8] = if english {
                [("text", "73%"), ("progress", "73"), ("color", "#30a46c"), ("title", "Kernel build"), ("body", "4 minutes left\nfile 812 of 1104"), ("rows", "Errors=0\nWarnings=12"),
                    ("history", "3 5 8 4 9 6 7 12 10 8"), ("buttons", "Stop=true\nLog=true")]
            } else {
                [("text", "73 %"), ("progress", "73"), ("color", "#30a46c"), ("title", "Сборка ядра"), ("body", "Осталось 4 минуты\nфайл 812 из 1104"), ("rows", "Ошибок=0\nПредупреждений=12"),
                    ("history", "3 5 8 4 9 6 7 12 10 8"), ("buttons", "Остановить=true\nЖурнал=true")]
            };
            data.hide("storage");
            data.write("build", &own);
            data.ask("build");
            data.refresh();
            (0..3).for_each(|_| s.draw());
            s.shot(&format!("widgets-{lang}"));
            widget_view::close();
            widgets::set_enabled(false);
        }, |_, _, _| {});
        screen_sized(W, H, move |s| {
            start(s);
            pages::open(&s.core, pages::PageKind::Settings);
            s.draw();
            s.shot(&format!("settings-{lang}"));
        }, |_, _, _| {});
    }
}

/// Снег складывает первые строки и уходит без следа.
#[test]
fn first_lines_are_drawn_by_snow() {
    for dark in [true, false] {
        screen(move |s| {
            i18n::set(i18n::Lang::Ru);
            s.root(|r, _| (r.dark, r.page) = (dark, ToolbarPage::ExtraKeys));
            s.draw();
            let snowing = |s: &Screen| lock(&s.core).sessions.active().unwrap().snow.is_some();
            {
                let mut c = lock(&s.core);
                let session = c.sessions.active_mut().unwrap();
                (session.running, session.snow) = (true, Some(Default::default()));
                session.feed("\x1b[1mДобро пожаловать в Arch Linux ARM!\x1b[0m\r\n\r\nПрограммы:\r\n - Найти:     pacman -Ss <слово>\r\n - Поставить: pacman -S <пакет>\r\n - Обновить:  pacman -Syu\r\n - Удалить:   pacman -R <пакет>\r\n - Через yay: yay -S <пакет>\r\n\r\nКоманда pkg работает в сессии Termux:\r\nНастройки → Arch Linux ARM\r\n\r\nСкрыть это: touch ~/.hushlogin\r\n\r\n\x1b[32muser@arch\x1b[0m \x1b[34m~\x1b[0m › ".as_bytes());
            }
            let start = Instant::now();
            let (mut frames, mut slow) = (0, Duration::ZERO);
            for (i, at) in [60, 200, 330, 460, 600, 800].into_iter().enumerate() {
                while start.elapsed() < Duration::from_millis(at) {
                    let one = Instant::now();
                    s.draw();
                    slow = slow.max(one.elapsed());
                    frames += 1;
                }
                s.shot(&format!("n{i}-{}", if dark { "dark" } else { "light" }));
            }
            println!("снег: кадров {frames}, самый долгий {slow:?}");
            std::thread::sleep(Duration::from_millis(900));
            s.draw();
            s.shot(if dark { "n9-dark" } else { "n9-light" });
            // Программа во весь экран снег отменяет.
            let mut c = lock(&s.core);
            let session = c.sessions.active_mut().unwrap();
            session.snow = Some(Default::default());
            session.feed(b"\x1b[?1049h");
            drop(c);
            s.draw();
            assert!(!snowing(s));
        });
    }
}

/// Своя клавиатура в окне программы: буквы, зажатые клавиши, панелька и меню окна.
#[test]
fn keyboard_types_into_program_windows() {
    use softkeys::Tab;
    use wayland::{probe, Command, Key, Press};
    screen(|s| {
        i18n::set(i18n::Lang::Ru);
        s.root(|r, _| (r.own_keyboard, r.page, r.glass_keys) = (true, ToolbarPage::ExtraKeys, false));
        probe::sent();
        probe::open(&mut lock(&s.core), 70, 360, 640);
        (0..2).for_each(|_| s.draw());
        s.shot("v0-window");
        let size = || probe::sent().into_iter().rev().find_map(|c| if let Command::Resize(70, w, h) = c { Some((w, h)) } else { None }).expect("программа узнаёт размер");
        let before = size();
        s.root(|r, cx| r.window_command(wayland::WindowCommand::Keyboard, cx));
        (0..2).for_each(|_| s.draw());
        // Программа сама подвинет поле ввода, раз места стало меньше.
        let after = size();
        assert!(after.0 == before.0 && after.1 < before.1, "{before:?} {after:?}");
        assert!(softkeys::shown(), "в окне открывается своя клавиатура");
        s.shot("v1-keyboard");
        probe::sent();
        let finger = |name: &str, phase| assert!(softkeys::touch(&TouchEvent { id: TouchId(9), phase, position: softkeys::spot(name), ..Default::default() }), "{name}");
        let tap = |name: &str| [Started, Ended].into_iter().for_each(|phase| finger(name, phase));
        let keys = || probe::sent().into_iter().filter(|c| matches!(c, Command::Keys(..) | Command::Press(..))).collect::<Vec<_>>();
        let press = |scan, down| Command::Press(70, Press { scan, down, ..Default::default() });
        let typed = || -> Vec<(Key, bool, bool)> {
            keys().into_iter().flat_map(|c| match c {
                Command::Keys(70, all) => all.into_iter().map(|k| (k.key, k.mods.ctrl, k.mods.shift)).collect::<Vec<_>>(),
                other => panic!("{other:?}"),
            }).collect()
        };
        ["п", "shift", "р", "пробел"].iter().for_each(|k| tap(k));
        assert_eq!(typed(), [(Key::Char('п'), false, false), (Key::Char('Р'), false, false), (Key::Char(' '), false, false)]);
        ["Ctrl", "м"].iter().for_each(|k| tap(k));
        assert_eq!(typed(), [(Key::Char('v'), true, false)]);
        // Стрелку, Enter и стирание окно держит столько же, сколько палец.
        for (name, scan) in [("←", 105), ("ввод", 28), ("стереть", 14), ("Esc", 1), ("Tab", 15)] {
            finger(name, Started);
            assert_eq!(keys(), [press(scan, true)], "{name}");
            finger(name, Ended);
            assert_eq!(keys(), [press(scan, false)], "{name}");
        }
        // Shift со стрелкой выделяет, а спрятанная клавиатура ничего не оставляет зажатым.
        ["shift", "→"].iter().for_each(|k| tap(k));
        assert_eq!(typed(), [(Key::Code(106), false, true)]);
        finger("←", Started);
        s.root(|r, _| r.set_keyboard(false));
        assert_eq!(keys(), [press(105, true), press(105, false)]);
        s.root(|r, _| r.set_keyboard(true));
        s.draw();
        // Строка панельки: сначала сама, потом целиком в окно.
        s.tap("softdock-text");
        s.draw();
        ["д", "а", "а", "стереть"].iter().for_each(|k| tap(k));
        assert!(keys().is_empty() && lock(&s.core).text_buf == "да");
        s.draw();
        s.shot("v2-text");
        tap("ввод");
        assert_eq!(typed(), [(Key::Char('д'), false, false), (Key::Char('а'), false, false)]);
        s.root(|r, cx| r.handle(UiCommand::KeysPanel(Some(Tab::Calc)), cx));
        s.draw();
        ["2", "+", "3"].iter().for_each(|k| s.tap(&format!("calc-{k}")));
        s.draw();
        s.tap("softpanel-answer");
        assert_eq!(typed(), [(Key::Char('5'), false, false)]);
        s.root(|r, cx| r.handle(UiCommand::KeysPanel(None), cx));
        s.draw();
        // Кнопка меню открывает меню окна, а «Назад» сначала прячет клавиатуру.
        s.tap("softdock-menu");
        assert!(s.root(|r, _| matches!(r.modal, ModalState::WindowMenu(_))));
        s.root(|r, cx| r.handle(UiCommand::CancelModal, cx));
        s.draw();
        // Прозрачность у окна своя. Под ней окно во всю высоту, а нажатое место остаётся на виду.
        s.root(|r, cx| r.window_command(wayland::WindowCommand::Glass, cx));
        s.draw();
        assert!(!s.root(|r, _| r.glass_keys) && lock(&s.core).ui.windows.glass == Some(true));
        assert!(size().1 > before.1, "окно выше: клавиатура лежит поверх");
        for (look, name) in [(softkeys::Look::Neon, "neon"), (softkeys::Look::Outline, "outline")] {
            lock(&s.core).ui.keys_look = look;
            for dark in [true, false] {
                s.root(|r, _| r.dark = dark);
                s.draw();
                s.shot(&format!("v3-{name}-{dark}"));
            }
        }
        s.root(|r, _| r.dark = true);
        s.draw();
        keys();
        ["п", "ввод"].iter().for_each(|k| tap(k));
        assert_eq!(keys().len(), 3, "буква, нажатие и отпускание Enter");
        // В терминале та же клавиатура остаётся открытой и пишет уже в него.
        s.root(|r, cx| r.window_command(wayland::WindowCommand::Terminal, cx));
        (0..2).for_each(|_| s.draw());
        assert!(softkeys::shown() && lock(&s.core).active_window().is_none());
        keys();
        tap("й");
        assert!(keys().is_empty());
        s.root(|r, cx| r.window_command(wayland::WindowCommand::Window, cx));
        (0..2).for_each(|_| s.draw());
        assert!(softkeys::shown() && s.root(|r, cx| r.back(cx)) && !softkeys::shown());
        assert_eq!(lock(&s.core).active_window(), Some(70));
    });
}

/// Праздничный снег на странице настроек: падает, не мешает нажимать, кончается и выключается.
#[test]
fn snow_falls_over_the_settings_page() {
    screen(|s| {
        i18n::set(i18n::Lang::Ru);
        pages::open(&s.core, pages::PageKind::Settings);
        s.draw();
        snow::HOLIDAY.set(true);
        snow::stop();
        let start = Instant::now();
        let mut longest = Duration::ZERO;
        for (i, at) in [1500, 3500].into_iter().enumerate() {
            while start.elapsed() < Duration::from_millis(at) {
                let t = Instant::now();
                s.draw();
                longest = longest.max(t.elapsed());
                std::thread::sleep(Duration::from_millis(40));
            }
            s.root(|r, _| r.dark = i == 1);
            s.draw();
            s.shot(&format!("w{i}-snow"));
        }
        eprintln!("снег в настройках: самый долгий кадр {longest:?}");
        // Снег лежит поверх, но выключатель под ним нажимается.
        lock(&s.core).pages.field = "снежинки".into();
        s.draw();
        s.shot("w2-switch");
        // В найденном одна строка, ползунок справа.
        s.touch(Started, 305., 286.);
        s.touch(Ended, 305., 286.);
        assert!(!lock(&s.core).ui.snow);
        s.draw();
        s.shot("w3-off");
        snow::HOLIDAY.set(false);
    });
}

/// Редактор, открытый с панельки своей клавиатуры, закрывается кнопками внизу, где только что были буквы.
#[test]
fn editor_opened_from_the_keyboard_can_be_left() {
    screen(|s| {
        i18n::set(i18n::Lang::Ru);
        lock(&s.core).config.macros = book().into();
        for answer in ["Не сохранять", "из списка"] {
            s.root(|r, cx| { r.own_keyboard = true; r.set_keyboard(true); r.handle(UiCommand::KeysPanel(Some(softkeys::Tab::Macros)), cx) });
            (0..2).for_each(|_| s.draw());
            s.tap(if answer == "из списка" { "softdock-edit" } else { "softdock-add" });
            (0..2).for_each(|_| s.draw());
            assert!(!softkeys::shown());
            if answer == "из списка" {
                s.root(|r, cx| r.handle(UiCommand::EditMacros(macro_editor::Action::Open(0)), cx));
                s.draw();
            }
            s.root(|r, cx| r.handle(UiCommand::EditMacros(macro_editor::Action::Mode(Mode::Loop)), cx));
            s.draw();
            assert!(s.root(|r, cx| r.back(cx)));
            s.draw();
            s.shot(&format!("x-leave-{}", answer.len()));
            s.tap("no");
            if answer == "из списка" {
                assert!(s.root(|r, cx| r.back(cx)), "из списка выходит «Назад»");
                s.draw();
            }
            assert!(lock(&s.core).editor.is_none(), "{answer}");
            (0..2).for_each(|_| s.draw());
            assert!(softkeys::shown(), "клавиатура вернулась");
        }
    });
}

/// Поиск в настройках — такое же поле, как у Android, а касание мимо него убирает клавиатуру.
#[test]
fn settings_field_is_edited_by_touch_and_left_by_a_tap_outside() {
    screen(|s| {
        i18n::set(i18n::Lang::Ru);
        pages::open(&s.core, pages::PageKind::Settings);
        s.root(|r, _| r.sync_route());
        s.draw();
        let core = s.core.clone();
        let state = || {
            let c = lock(&core);
            (c.pages.field.clone(), c.pages.field_sel, c.pages.field_menu, c.pages.field_focused)
        };
        let shown = |s: &mut Screen| s.root(|r, _| r.keyboard_shown);
        let y = s.place("page-field").1;
        s.tap("page-field");
        assert!(state().3 && shown(s) && !state().2, "первое касание только ставит курсор");
        s.tap("page-field");
        assert!(state().2, "второе открывает меню");
        lock(&core).commit_text("git bh");
        s.draw();
        assert_eq!(state().1, (6, 6));
        s.shot("s8-typed");
        // Касание по пустому месту страницы, как на снимке с телефона.
        s.touch(Started, 270., 500.);
        s.touch(Ended, 270., 500.);
        assert!(!state().3 && !shown(s) && state().0 == "git bh");
        s.shot("s8-left");
        // Курсор ставится пальцем, буква встаёт на его место.
        s.touch(Started, 24., y);
        s.touch(Ended, 24., y);
        assert!(state().3 && shown(s) && state().1 == (0, 0));
        lock(&core).commit_text("я");
        lock(&core).commit_text("\u{7f}");
        // Клавиши правят поле и не уходят в терминал.
        for code in [22, 112, 123] {
            assert!(lock(&core).hardware_key(&keys::Key { code, ..Default::default() }));
        }
        assert_eq!((state().0.as_str(), state().1), ("gt bh", (5, 5)));
        s.draw();
        s.hold(Started, 34., 34., y);
        s.hold(Ended, 34., 34., y);
        assert_eq!((state().1, state().2), ((0, 2), true));
        s.draw();
        s.shot("s8-menu");
        s.tap("page-cut");
        assert_eq!((state().0.as_str(), state().2, android::get_clipboard().as_str()), (" bh", false, "gt"));
        assert!(lock(&core).hardware_key(&keys::Key { code: 50, ctrl: true, ..Default::default() }));
        assert_eq!(state().0, "gt bh");
        // Крестик стирает, но клавиатуру оставляет.
        s.draw();
        s.tap("page-field-clear");
        assert!(state() == (String::new(), (0, 0), false, true) && shown(s));
        // В код сопряжения идут только шесть цифр, и из буфера тоже.
        android::set_clipboard("12-34 567");
        lock(&core).pages.kind = Some(pages::PageKind::Adb);
        lock(&core).pages.edit(crate::draft_field::DraftCommand::Menu(crate::draft_field::PASTE));
        assert_eq!(state().0, "123456");
    });
}

/// Своя клавиатура открывается у любого поля приложения, правит его и ничего не шлёт в терминал.
#[test]
fn own_keyboard_serves_every_field() {
    use crate::{draft_field::{DraftCommand, PASTE}, form::Line, macro_editor::Action as A};
    screen(|s| {
        i18n::set(i18n::Lang::Ru);
        let (tx, typed) = std::sync::mpsc::channel();
        let id = {
            let mut c = lock(&s.core);
            c.config.macros = book().into();
            let session = c.sessions.active_mut().unwrap();
            (session.running, session.writer_tx) = (true, Some(tx));
            session.id
        };
        let core = s.core.clone();
        let tap = |s: &mut Screen, name: &str| {
            let position = softkeys::spot(name);
            for phase in [Started, Ended] {
                assert!(softkeys::touch(&TouchEvent { id: TouchId(9), phase, position, ..Default::default() }), "{name}");
            }
            (0..2).for_each(|_| s.draw());
        };
        let open = |s: &mut Screen| {
            s.root(|r, _| { (r.own_keyboard, r.toolbar_visible) = (true, false); r.set_keyboard(true) });
            (0..2).for_each(|_| s.draw());
            while softkeys::language() != "ru" {
                let position = softkeys::spot("язык");
                [Started, Ended].map(|phase| softkeys::touch(&TouchEvent { id: TouchId(9), phase, position, ..Default::default() }));
                s.draw();
            }
        };
        open(s);
        // Панелька была открыта на тексте и такой останется.
        s.root(|r, cx| r.handle(UiCommand::KeysPanel(Some(softkeys::Tab::Text)), cx));

        // Страница: клавиатура уступает место и возвращается уже к полю.
        s.root(|r, cx| r.handle_page(PageCmd::OpenMod(pages::PageKind::Settings), cx));
        (0..2).for_each(|_| s.draw());
        assert!(!softkeys::shown());
        s.tap("page-field");
        (0..2).for_each(|_| s.draw());
        assert!(softkeys::shown());
        let field = || { let c = lock(&core); (c.pages.field.clone(), c.pages.field_sel) };
        for key in ["shift", "с", "н", "е", "г", "пробел", "стереть", "←", "о"] {
            tap(s, key);
        }
        assert_eq!(field(), ("Снеог".into(), (8, 8)));
        s.shot("f0-settings");
        for key in ["Ctrl", "ф", "Ctrl", "ч"] {
            tap(s, key);
        }
        assert_eq!((field().0.as_str(), android::get_clipboard().as_str()), ("", "Снеог"));
        // Ctrl с другой буквой ничего не печатает.
        ["Ctrl", "к", "Ctrl", "м"].map(|key| tap(s, key));
        assert_eq!(field().0, "Снеог");
        // «Назад» прячет клавиатуру, страница остаётся. Касание поля её возвращает, Enter снова прячет.
        assert!(s.root(|r, cx| r.back(cx)));
        s.draw();
        assert!(!softkeys::shown() && lock(&core).pages.kind.is_some());
        s.tap("page-field");
        s.draw();
        tap(s, "ввод");
        assert!(!softkeys::shown() && field().0 == "Снеог");
        s.tap("page-field");
        s.draw();
        assert!(softkeys::shown() && !lock(&core).pages.field_menu);
        s.touch(Started, 200., 300.);
        s.touch(Ended, 200., 300.);
        assert!(!softkeys::shown() && !lock(&core).pages.field_focused);
        s.root(|r, cx| r.handle_page(PageCmd::OpenMod(pages::PageKind::Adb), cx));
        s.draw();
        s.tap("page-field");
        (0..2).for_each(|_| s.draw());
        ["?123", "1", "-", "2", "спрятать"].map(|key| tap(s, key));
        assert_eq!(field().0, "12");
        assert!(!softkeys::shown());
        while lock(&core).pages.kind.is_some() {
            s.root(|r, cx| r.handle_page(PageCmd::Close, cx));
        }
        (0..2).for_each(|_| s.draw());
        assert!(softkeys::shown() && lock(&core).dock() == Some(softkeys::Tab::Text), "в терминале всё как было");

        // Имя сеанса. Сначала клавиатура в терминале спрятана, после окна она опять спрятана.
        s.root(|r, _| r.set_keyboard(false));
        s.root(|r, cx| r.handle(UiCommand::StartRenameSession(id), cx));
        (0..2).for_each(|_| s.draw());
        assert!(softkeys::shown());
        let name = || lock(&core).rename.clone();
        lock(&core).rename = Line::new("сервер".into());
        ["Home", "м", "о", "й", "пробел"].map(|key| tap(s, key));
        assert_eq!((name().text.as_str(), name().sel), ("мой сервер", (7, 7)));
        let (x, y) = s.place("rename-field");
        s.hold(Started, x - 100., x - 100., y);
        s.hold(Ended, x - 100., x - 100., y);
        (0..2).for_each(|_| s.draw());
        assert!(name().menu && name().sel.0 != name().sel.1, "{:?}", name());
        s.shot("f1-rename");
        s.tap("rename-copy");
        assert!(!name().menu && !android::get_clipboard().is_empty());
        tap(s, "ввод");
        assert!(s.root(|r, _| r.modal == ModalState::None));
        assert_eq!(lock(&core).sessions.by_id(id).unwrap().custom_name.as_deref(), Some("мой сервер"));
        (0..2).for_each(|_| s.draw());
        assert!(!softkeys::shown());

        // Макрос: имя и текст, Enter в тексте начинает строку.
        open(s);
        s.root(|r, cx| r.handle(UiCommand::EditMacros(A::New), cx));
        (0..2).for_each(|_| s.draw());
        assert!(!softkeys::shown());
        s.tap("name");
        (0..2).for_each(|_| s.draw());
        ["д", "а", "←", "в"].map(|key| tap(s, key));
        assert_eq!(s.editor(|e| e.button().name.clone()), "два");
        s.shot("f2-macro-name");
        tap(s, "ввод");
        assert!(!softkeys::shown() && !s.editor(|e| e.typing()));
        s.tap("add-Text");
        (0..2).for_each(|_| s.draw());
        assert!(softkeys::shown());
        ["п", "ввод", "ы", "ь", "Home", "End", "←", "стереть"].map(|key| tap(s, key));
        assert_eq!(s.editor(|e| e.text().0.to_owned()), "п\nь");
        android::set_clipboard(&"длинная строка ".repeat(14));
        s.root(|r, cx| r.handle(UiCommand::EditMacros(A::Edit(DraftCommand::Menu(PASTE))), cx));
        (0..3).for_each(|_| s.draw());
        let end = s.editor(|e| e.sel().1);
        let (x, y) = s.place("field");
        s.touch(Started, x, y);
        s.touch(Ended, x, y);
        let at = s.editor(|e| e.sel());
        assert!(at.0 == at.1 && at.1 > 3 && at.1 < end, "{at:?} {end}");
        s.hold(Started, x, x, y);
        s.hold(Ended, x, x, y);
        (0..2).for_each(|_| s.draw());
        assert!(s.editor(|e| e.menu && e.marked().0));
        s.shot("f3-macro-text");
        let long = s.editor(|e| e.text().0.len());
        s.tap("macro-cut");
        assert!(s.editor(|e| !e.menu && e.text().0.len() < long));
        // Клавиатура Android, включённая посреди набора, получает то же поле.
        s.root(|r, cx| r.handle(UiCommand::ToggleOwnKeyboard, cx));
        s.draw();
        assert!(!softkeys::shown() && s.root(|r, _| r.keyboard_shown) && s.editor(|e| e.typing()));
        s.root(|r, cx| { r.handle(UiCommand::ToggleOwnKeyboard, cx); r.handle(UiCommand::EditMacros(A::Discard), cx) });
        (0..2).for_each(|_| s.draw());
        assert!(lock(&core).editor.is_none() && softkeys::shown(), "в терминале она была открыта");
        assert!(typed.try_recv().is_err(), "в терминал ничего не ушло");
    });
}

/// Телефон боком: поле, в которое печатают, видно над клавиатурой.
#[test]
fn fields_stay_above_the_keyboard_sideways() {
    use crate::macro_editor::Action as A;
    screen_sized(800., 360., |s| {
        i18n::set(i18n::Lang::Ru);
        let id = lock(&s.core).sessions.active().unwrap().id;
        let top = 360. - softkeys::height(true);
        let seen = |s: &mut Screen, name: &str| {
            (0..3).for_each(|_| s.draw());
            s.shot(&format!("g-{name}"));
            let y = s.place(name).1;
            assert!(softkeys::shown() && (10. ..top - 10.).contains(&y), "{name}: {y}, клавиши с {top}");
        };
        s.root(|r, _| (r.own_keyboard, r.toolbar_visible) = (true, false));
        s.root(|r, cx| r.handle_page(PageCmd::OpenMod(pages::PageKind::Settings), cx));
        s.draw();
        s.tap("page-field");
        seen(s, "page-field");
        s.root(|r, cx| r.handle_page(PageCmd::Close, cx));
        s.root(|r, cx| r.handle(UiCommand::StartRenameSession(id), cx));
        seen(s, "rename-field");
        s.root(|r, cx| r.handle(UiCommand::CancelModal, cx));
        s.root(|r, cx| r.handle(UiCommand::EditMacros(A::New), cx));
        s.root(|r, cx| r.handle(UiCommand::EditMacros(A::Name), cx));
        seen(s, "name");
        s.root(|r, cx| r.handle(UiCommand::EditMacros(A::Add(macro_editor::Kind::Text)), cx));
        seen(s, "field");
    }, |_, _, _| {});
}

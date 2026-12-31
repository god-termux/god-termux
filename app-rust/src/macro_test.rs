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
        self.w.dispatch_event(PlatformInput::Touch(e), self.cx);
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
        assert!((0. ..360.).contains(&x) && (0. ..760.).contains(&y), "{id} за экраном: {x} {y}");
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
        assert!((top - 20. ..=top + 0.1).contains(&cursor(s)), "курсор {} клавиши {top}", cursor(s));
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
            while start.elapsed() < Duration::from_millis(800) {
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

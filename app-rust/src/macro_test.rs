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
        let area = gpui::Bounds { origin: point(px(0.), px(0.)), size: gpui::size(px(360.), px(760.)) };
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
            while start.elapsed() < Duration::from_millis(1900) {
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
            assert!((2..=3).contains(&flips), "{flips}");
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

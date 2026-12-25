//! Редактор макросов без телефона: настоящие касания по настоящей раскладке.
//! С `MACRO_PNG=папка` сохраняет кадры картинками.
use super::*;
use crate::{
    macro_editor::Sheet,
    macro_ui::PLACES,
    macros::{Book, Mode},
    rakit_test::{Gpu, Lent},
};
use gpui::{point, AnyWindowHandle, DevicePixels, PlatformHeadlessRenderer, PlatformInput, TouchEvent, TouchId, TouchPhase::*};
use std::cell::RefCell;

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
        window.update(cx, |_, w, cx| f(&mut Screen { w, cx, gpu, core })).unwrap();
    });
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

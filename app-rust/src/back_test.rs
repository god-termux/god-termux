//! Системная «Назад» и второе окно в том же процессе.
use super::*;
use crate::macro_editor::Action as Edit;

fn core() -> Shared {
    let mut sessions = SessionManager::new();
    let sid = sessions.add_session(24, 80, 100).unwrap();
    let bounds = Arc::new(Mutex::new(SplitRect::new(0., 0., 360., 640.)));
    split_test::test_core(sessions, PaneManager::new(sid), bounds)
}

#[test]
fn back_closes_one_thing_at_a_time() {
    let done = Rc::new(std::cell::Cell::new(false));
    let out = done.clone();
    let platform = gpui::bench_platform(None, Arc::new(gpui::NoopTextSystem));
    Application::with_platform(platform_wrap::TerminalPlatform::wrap(platform)).run(move |cx| {
        let core = core();
        let root = cx.new(|_| Root::new(core.clone()));
        root.update(cx, |root, cx| {
            // Java отдаёт клавишу сразу, решение принимает главный поток.
            assert!(lock(&core).hardware_key(&keys::Key { code: 4, ..Default::default() }) && lock(&core).back);
            assert!(!root.back(cx), "на терминале закрывать нечего");

            // Меню поверх вложенной страницы, страница поверх настроек.
            root.handle(UiCommand::OpenPage(pages::PageKind::Settings), cx);
            root.handle_page(PageCmd::OpenMod(pages::PageKind::Prefix), cx);
            root.handle(UiCommand::OpenHelp, cx);
            assert!(root.back(cx) && matches!(root.modal, ModalState::None));
            for left in [Some(pages::PageKind::Settings), None] {
                assert!(root.back(cx) && lock(&core).pages.kind == left);
            }
            assert!(lock(&core).route == Route::Terminal);

            root.handle(UiCommand::OpenDrawer, cx);
            assert!(root.back(cx) && !root.drawer_open);

            root.handle(UiCommand::SelectAll, cx);
            let selected = || lock(&core).sessions.active().unwrap().selection.is_some();
            assert!(selected() && root.back(cx) && !selected());

            // Редактор макросов закрывается по страницам.
            root.handle(UiCommand::EditMacros(Edit::List), cx);
            assert!(root.back(cx) && lock(&core).editor.is_none());

            assert!(!root.back(cx) && lock(&core).sessions.len() == 1);
        });
        out.set(true);
        cx.quit();
    });
    assert!(done.get());
}

#[test]
fn next_window_keeps_sessions_until_exit() {
    let core = core();
    let mut c = lock(&core);
    let id = c.sessions.active().unwrap().id;
    c.pages.kind = Some(pages::PageKind::Settings);
    (c.fullscreen, c.back, c.route) = (true, true, Route::Field);
    let (tx, rx) = async_channel::bounded(1);
    c.reopen(tx);
    assert!(!c.fullscreen && !c.back && c.pages.kind.is_none() && c.route == Route::Terminal);
    assert_eq!((c.sessions.session_ids(), c.panes.as_ref().unwrap().focused_session_id()), (vec![id], Some(id)));
    c.repaint();
    assert!(rx.try_recv().is_ok(), "перерисовку получает новое окно");

    // После «Выхода» всё начинается заново, а номера сеансов не повторяются.
    c.quit = true;
    c.reopen(async_channel::bounded(1).0);
    assert!(!c.quit && c.sessions.is_empty() && c.panes.is_none());
    assert_ne!(c.sessions.add_session(24, 80, 100), Some(id));
}

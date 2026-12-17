//! Exercise GPUI touch dispatch across full redraws without starting Android or a PTY.
use super::*;
use gpui::{
    point, AnyWindowHandle, NoopTextSystem, PlatformInput, TouchEvent, TouchId, TouchPhase::*,
};

#[test]
fn split_touch_survives_redraw_and_cancel() {
    let mut sessions = SessionManager::new();
    let left = sessions.add_session(24, 80, 100).unwrap();
    let right = sessions.add_session_inactive(24, 80, 100).unwrap();
    let input = |session: &mut session::Session| {
        let (tx, rx) = std::sync::mpsc::channel();
        session.running = true;
        session.writer_tx = Some(tx);
        rx
    };
    let left_rx = input(sessions.by_id_mut(left).unwrap());
    let right_rx = input(sessions.by_id_mut(right).unwrap());
    let mut panes = PaneManager::new(left);
    panes.split(0, SplitOrientation::Horizontal, right).unwrap();
    let bounds = Arc::new(Mutex::new(SplitRect::new(0., 0., 0., 0.)));
    let core = Arc::new(Mutex::new(Core {
        sessions,
        panes: Some(panes),
        split_bounds: bounds.clone(),
        config: TermuxConfig::default(),
        mods: ModifiersState::default(),
        last_tap: [0; 4],
        repaint: async_channel::bounded(1).0,
        home: PathBuf::new(),
        route: Route::Terminal,
        text_buf: String::new(),
        rename_buf: String::new(),
        rename_index: 0,
        wake_lock: false,
        quit: false,
        pages: PageData::default(),
    }));
    let platform = gpui::bench_platform(None, Arc::new(NoopTextSystem));
    Application::with_platform(platform_wrap::TerminalPlatform::wrap(platform)).run(move |cx| {
        let model = core.clone();
        let window: AnyWindowHandle = cx
            .open_window(WindowOptions::default(), move |_, cx| {
                cx.new(|_| Root::new(model))
            })
            .unwrap()
            .into();
        window
            .update(cx, |view, w, cx| {
                w.draw(cx).clear(cx);
                let b = *bounds.lock().unwrap();
                assert!(b.w > 200. && b.h > 100., "{b:?}");
                let x = b.x + b.w / 2.;
                let y = b.y + b.h / 2.;
                let grid = || {
                    lock(&core)
                        .sessions
                        .by_id(left)
                        .unwrap()
                        .parser
                        .screen()
                        .size()
                };
                let initial = grid();
                // Change the available height and check the PTY grid in the same frame.
                let root = view.downcast::<Root>().ok().unwrap();
                root.update(cx, |root, cx| {
                    root.toolbar_visible = false;
                    cx.notify();
                });
                w.draw(cx).clear(cx);
                assert!(bounds.lock().unwrap().h > b.h);
                assert!(grid().0 > initial.0);
                root.update(cx, |root, cx| {
                    root.toolbar_visible = true;
                    cx.notify();
                });
                w.draw(cx).clear(cx);
                assert_eq!(grid(), initial);
                let mut touch = |phase, x, y| {
                    w.dispatch_event(
                        PlatformInput::Touch(TouchEvent {
                            id: TouchId(1),
                            phase,
                            position: point(px(x), px(y)),
                            predicted_position: None,
                            force: None,
                        }),
                        cx,
                    );
                    w.draw(cx).clear(cx);
                };
                touch(Started, x + 6., y);
                touch(Moved, x + 36., y);
                touch(Moved, x + 66., y);
                assert_eq!(grid(), initial);
                touch(Cancelled, x + 66., y);
                assert_eq!(grid(), initial);
                touch(Started, x + 6., y);
                touch(Moved, x + 36., y);
                touch(Ended, x + 66., y);
                assert!(grid().1 > initial.1);
                let (_, gaps) = lock(&core).panes.as_ref().unwrap().layout(b);
                assert!((gaps[0].gap.center_x() - x - 60.).abs() <= 1.);
                touch(Started, b.right() - 45., y);
                touch(Ended, b.right() - 45., y);
                assert_eq!(lock(&core).sessions.active().unwrap().id, right);
                lock(&core).commit_text("r");
                assert_eq!(right_rx.try_recv().unwrap(), b"r");
                assert!(left_rx.try_recv().is_err());
                lock(&core)
                    .sessions
                    .by_id_mut(left)
                    .unwrap()
                    .feed(&b"history\r\n".repeat(300));
                touch(Started, b.x + 75., y);
                touch(Moved, b.x + 75., y + 80.);
                touch(Cancelled, b.x + 75., y + 80.);
                assert_eq!(lock(&core).sessions.active().unwrap().id, left);
                assert!(
                    lock(&core)
                        .sessions
                        .by_id(left)
                        .unwrap()
                        .parser
                        .screen()
                        .scrollback()
                        > 0
                );
                assert_eq!(
                    lock(&core)
                        .sessions
                        .by_id(right)
                        .unwrap()
                        .parser
                        .screen()
                        .scrollback(),
                    0
                );
                let (panels, _) = lock(&core).panes.as_ref().unwrap().layout(b);
                let header = (b.x + 12., b.y + 10.);
                let destination = panels[1].rect.center_x();
                touch(Started, header.0, header.1);
                touch(Moved, x, y);
                touch(Moved, destination, y);
                touch(Ended, destination, y);
                assert_eq!(lock(&core).panes.as_ref().unwrap().tree.leaf_ids(), [1, 0]);
                assert_eq!(lock(&core).sessions.active().unwrap().id, left);
                lock(&core).commit_text("l");
                assert_eq!(left_rx.try_recv().unwrap(), b"l");
                assert!(right_rx.try_recv().is_err());

                // Tap the close button inside the expanded divider hit zone.
                let close_x = panels[0].rect.right() - 5.;
                touch(Started, close_x, header.1);
                touch(Ended, close_x, header.1);
                assert_eq!(lock(&core).panes.as_ref().unwrap().count(), 1);
                assert_eq!(lock(&core).sessions.len(), 2);
                assert_eq!(lock(&core).sessions.active().unwrap().id, left);
            })
            .unwrap();
    });
}

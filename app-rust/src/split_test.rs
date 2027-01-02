//! Exercise GPUI touch dispatch across full redraws without starting Android or a PTY.
use super::*;
use gpui::{
    point, AnyWindowHandle, NoopTextSystem, PlatformInput, TouchEvent, TouchId, TouchPhase::*,
};

/// Черновик с курсором в конце, как после обычного набора.
pub(crate) fn draft(text: &str) -> ImeEvent {
    ImeEvent::Draft(text.into(), [text.encode_utf16().count(); 2])
}

pub(crate) fn test_core(
    sessions: SessionManager,
    panes: PaneManager,
    bounds: Arc<Mutex<SplitRect>>,
) -> Shared {
    Arc::new(Mutex::new(Core {
        sessions,
        panes: Some(panes),
        split_bounds: bounds,
        config: TermuxConfig::default(),
        player: Default::default(),
        talk: Default::default(),
        calc: Default::default(),
        dock_tab: Default::default(),
        dock_full: false,
        editor: None,
        mods: ModifiersState::default(),
        last_tap: [0; 4],
        repaint: async_channel::bounded(1).0,
        home: PathBuf::new(),
        route: Route::Terminal,
        window_keys: Vec::new(),
        text_buf: String::new(),
        text_sel: (0, 0),
        text_menu: false,
        rename: Default::default(),
        rename_id: 0,
        form_done: false,
        wake_lock: false,
        quit: false,
        pages: PageData::default(),
        ui: Default::default(),
        saved: None,
        shared: false,
        reload: false,
        back: false,
        fullscreen: false,
        offer: None,
        mod_host: Default::default(),
    }))
}

#[test]
fn keyboard_suggestions_replace_the_draft_and_submit_once() {
    let mut sessions = SessionManager::new();
    let sid = sessions.add_session(24, 80, 100).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let session = sessions.active_mut().unwrap();
    session.running = true;
    session.writer_tx = Some(tx);
    let bounds = Arc::new(Mutex::new(SplitRect::new(0., 0., 360., 640.)));
    let shared = test_core(sessions, PaneManager::new(sid), bounds);
    let mut root = Root::new(shared.clone());
    root.page = ToolbarPage::TextInput;
    root.sync_route();
    for word in [
        "п",
        "пр",
        "при",
        "привет",
        "привет ",
        "привет м",
        "привет мир",
    ] {
        lock(&shared).ime_event(draft(word));
        assert_eq!(root.props().text_input_buffer, word);
    }
    lock(&shared).ime_event(ImeEvent::Direct("stale".into()));
    root.page = ToolbarPage::ExtraKeys;
    root.sync_route();
    lock(&shared).ime_event(ImeEvent::SendDraft("stale".into()));
    assert!(rx.try_recv().is_err());
    lock(&shared).ime_event(ImeEvent::Direct("x".into()));
    assert_eq!(rx.try_recv().unwrap(), b"x");
    root.page = ToolbarPage::TextInput;
    root.sync_route();
    assert_eq!(root.props().text_input_buffer, "привет мир");
    lock(&shared).ime_event(ImeEvent::SendDraft("привет, мир!".into()));
    // Как в Termux: текст уходит без Enter, Enter шлёт только пустое поле.
    assert_eq!(rx.try_recv().unwrap(), "привет, мир!".as_bytes());
    assert!(rx.try_recv().is_err());
    assert!(root.props().text_input_buffer.is_empty());
    lock(&shared).ime_event(ImeEvent::SendDraft(String::new()));
    assert_eq!(rx.try_recv().unwrap(), b"\r");
    // Касание терминала забирает ввод у поля, черновик остаётся.
    lock(&shared).ime_event(draft("черновик"));
    root.draft_blurred = true;
    root.sync_route();
    lock(&shared).ime_event(ImeEvent::Direct("\r".into()));
    assert_eq!(rx.try_recv().unwrap(), b"\r");
    assert_eq!(root.props().text_input_buffer, "черновик");
    root.draft_blurred = false;
    root.sync_route();
    lock(&shared).ime_event(ImeEvent::Direct("late".into()));
    assert!(rx.try_recv().is_err());
    // Уход со страницы сбрасывает это состояние: при возврате поле снова в фокусе.
    root.draft_blurred = true;
    root.page = ToolbarPage::ExtraKeys;
    root.sync_route();
    assert!(!root.draft_blurred);
    root.page = ToolbarPage::TextInput;
    root.sync_route();
    lock(&shared).ime_event(draft("новое"));
    lock(&shared).ime_event(draft(""));
    assert!(root.props().text_input_buffer.is_empty());
    assert!(rx.try_recv().is_err());
}

fn check_selection_edges(root: &gpui::Entity<Root>, w: &mut Window, cx: &mut App) {
    let core = root.read(cx).core.clone();
    let (x, y, cw, ch) = {
        let cache = root.read(cx).pane_caches[&0].lock().unwrap();
        (cache.origin_x, cache.origin_y, cache.cw, cache.ch)
    };
    let (rows, cols) = lock(&core)
        .sessions
        .active()
        .unwrap()
        .parser
        .screen()
        .size();
    let right = x + f32::from(cols) * cw;
    let bottom = y + f32::from(rows) * ch;
    lock(&core)
        .sessions
        .active_mut()
        .unwrap()
        .feed(&b"abcd\r\n".repeat(usize::from(rows) + 20));
    w.refresh();
    w.draw(cx).clear(cx);
    let long_press = |phase, px_x, px_y, w: &mut Window, cx: &mut App| {
        w.dispatch_event(
            PlatformInput::LongPress(gpui::LongPressEvent {
                phase,
                start_position: point(px(x + 1.), px(y + 2.5 * ch)),
                position: point(px(px_x), px(px_y)),
            }),
            cx,
        );
        w.draw(cx).clear(cx);
    };
    long_press(Started, x + 1., y + 2.5 * ch, w, cx);
    assert_eq!(
        lock(&core).sessions.active_mut().unwrap().selected_text(),
        "abcd"
    );
    long_press(Moved, x - 20., y - 5., w, cx);
    root.update(cx, |r, _| {
        assert!(r.step_selection_scroll());
        assert!(r.step_selection_scroll());
    });
    w.draw(cx).clear(cx);
    assert_eq!(
        lock(&core)
            .sessions
            .active_mut()
            .unwrap()
            .selected_text()
            .lines()
            .count(),
        5
    );
    long_press(Ended, x - 20., y - 5., w, cx);
    assert!(root.read(cx).selection_scroll.is_none());

    let touch = |phase, tx, ty, w: &mut Window, cx: &mut App| {
        w.dispatch_event(
            PlatformInput::Touch(TouchEvent {
                id: TouchId(7),
                phase,
                position: point(px(tx), px(ty)),
                predicted_position: None,
                force: None,
            }),
            cx,
        );
        w.draw(cx).clear(cx);
    };
    let grip =
        |idx, start| renderer::selection_handle_geometry(x, y, rows, cols, cw, ch, idx, start);
    let (_, _, hx, hy) = grip(0, true);
    touch(Started, hx, hy, w, cx);
    touch(Moved, x - 16., y - 2., w, cx);
    root.update(cx, |r, _| assert!(r.step_selection_scroll()));
    touch(Cancelled, x - 16., y - 2., w, cx);
    assert!(root.read(cx).selection_scroll.is_none());
    let (_, _, hx, hy) = grip(5 * usize::from(cols) + 3, false);
    touch(Started, hx, hy, w, cx);
    touch(Moved, right + 30., bottom + 5., w, cx);
    root.update(cx, |r, _| {
        assert_eq!(
            r.selection_scroll.as_ref().unwrap().0.idx,
            usize::from(rows) * usize::from(cols) - 1
        );
        assert!(r.step_selection_scroll());
    });
    touch(Moved, right + 30., bottom - ch * 4., w, cx);
    assert!(root.read(cx).selection_scroll.is_none());
    touch(Ended, right + 30., bottom - ch * 4., w, cx);
    {
        let mut c = lock(&core);
        assert_eq!(c.sessions.get(1).unwrap().parser.screen().scrollback(), 0);
        let s = c.sessions.active_mut().unwrap();
        assert_eq!(s.parser.screen().scrollback(), 2);
        assert!(s.selected_text().contains("abcd\nabcd"));
        s.selection = None;
        s.scroll_lines(-100.);
    }
    w.refresh();
    w.draw(cx).clear(cx);
    touch(Started, x + 2., y + ch, w, cx);
    touch(Moved, x + 92., y + ch, w, cx);
    touch(Ended, x + 92., y + ch, w, cx);
    assert!(root.read(cx).drawer_open);
    root.update(cx, |r, cx| r.handle(UiCommand::CloseDrawer, cx));
    w.draw(cx).clear(cx);
}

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
    let core = test_core(sessions, panes, bounds.clone());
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
                assert!(root.read(cx).props().toolbar_nav_visible);
                root.update(cx, |r, cx| {
                    r.handle(UiCommand::ToggleToolbarNav, cx);
                    assert!(!r.props().toolbar_nav_visible);
                    r.handle(UiCommand::ToggleToolbarNav, cx);
                });
                // Both terminal grids must fit within their own borders and scrollbar gutters.
                for panel in lock(&core).panes.as_ref().unwrap().layout(b).0 {
                    let cache = root.read(cx).pane_caches[&panel.pane_id].lock().unwrap();
                    assert!(cache.origin_x >= panel.rect.x + split::PANE_BORDER_DP);
                    assert!(
                        cache.origin_y
                            >= panel.rect.y + split::PANE_BORDER_DP + split::HEADER_HEIGHT_DP
                    );
                    assert!(
                        cache.origin_x
                            + initial.1 as f32 * cache.cw
                            + renderer::SCROLLBAR_GUTTER_DP
                            <= panel.rect.right() - split::PANE_BORDER_DP + 0.01
                    );
                    assert!(
                        cache.origin_y + initial.0 as f32 * cache.ch
                            <= panel.rect.bottom() - split::PANE_BORDER_DP + 0.01
                    );
                }
                // A solid block takes the glyph path but is visible in the headless
                // scene even with NoopTextSystem. The first handle overlaps this cell.
                {
                    let mut core = lock(&core);
                    let session = core.sessions.by_id_mut(left).unwrap();
                    session.feed("█".as_bytes());
                    session.selection = Some((0, 0));
                }
                w.refresh();
                w.draw(cx).clear(cx);
                let (ox, oy) = {
                    let cache = root.read(cx).pane_caches[&0].lock().unwrap();
                    (
                        cache.origin_x * w.scale_factor(),
                        cache.origin_y * w.scale_factor(),
                    )
                };
                let scene = w.rendered_scene();
                let grip = scene
                    .quads
                    .iter()
                    .find(|q| {
                        q.background.as_solid() == Some(ThemePalette::dark().accent.opacity(0.22))
                            && q.corner_radii.top_left.0 > 0.
                    })
                    .expect("selection handle");
                let block = scene
                    .quads
                    .iter()
                    .find(|q| {
                        (q.bounds.origin.x.0 - ox).abs() < 1.
                            && (q.bounds.origin.y.0 - oy).abs() < 1.
                            && q.background.as_solid() == Some(rgb(0xffffff).into())
                    })
                    .expect("selected block character");
                assert!(block.order > grip.order);
                lock(&core).sessions.by_id_mut(left).unwrap().selection = None;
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
                root.update(cx, |r, cx| {
                    r.handle(UiCommand::SetToolbarPage(ToolbarPage::TextInput), cx);
                    lock(&core).ime_event(draft("при🙂"));
                    assert_eq!(r.props().text_input_sel, ("при🙂".len(), "при🙂".len()));
                    r.handle(UiCommand::Draft(DraftCommand::Select(2, 6)), cx);
                    assert_eq!(r.props().text_input_sel, (2, 6));
                    assert!(r.props().text_input_menu);
                });
                w.draw(cx).clear(cx);
                root.update(cx, |r, cx| {
                    lock(&core).ime_event(draft("привет"));
                    assert!(!r.props().text_input_menu, "правка закрывает меню");
                    lock(&core).ime_event(ImeEvent::SendDraft("привет".into()));
                    assert!(r.props().text_input_buffer.is_empty());
                    assert_eq!(left_rx.try_recv().unwrap(), "привет".as_bytes());
                    assert!(left_rx.try_recv().is_err());
                    assert!(right_rx.try_recv().is_err());
                    r.canvas_action(CanvasAction::ShowIme, cx);
                    assert!(lock(&core).route == Route::Terminal);
                    r.handle(UiCommand::Draft(DraftCommand::Tap(0)), cx);
                    assert!(lock(&core).route == Route::TextInput);
                    lock(&core).ime_event(draft("черновик"));
                });
                w.draw(cx).clear(cx);
                let tap = |x: f32, y: f32, w: &mut Window, cx: &mut App| {
                    for phase in [Started, Ended] {
                        w.dispatch_event(
                            PlatformInput::Touch(TouchEvent {
                                id: TouchId(18),
                                force: None,
                                phase,
                                position: point(px(x), px(y)),
                                predicted_position: None,
                            }),
                            cx,
                        );
                        w.draw(cx).clear(cx);
                    }
                };
                // A single tap on the other pane should route input to its PTY.
                tap(b.right() - 45., y, w, cx);
                {
                    let mut c = lock(&core);
                    assert_eq!(c.sessions.active().unwrap().id, right);
                    assert!(c.route == Route::Terminal);
                    c.ime_event(draft("late"));
                    c.ime_event(ImeEvent::Direct("r".into()));
                    assert_eq!(c.text_buf, "черновик");
                    assert_eq!(right_rx.try_recv().unwrap(), b"r");
                    assert!(left_rx.try_recv().is_err());
                }
                root.update(cx, |r, cx| {
                    r.handle(UiCommand::Draft(DraftCommand::Tap(0)), cx);
                    assert!(lock(&core).route == Route::TextInput);
                    assert_eq!(r.props().text_input_buffer, "черновик");
                });
                w.draw(cx).clear(cx);
                tap(b.x + 45., y, w, cx);
                assert_eq!(lock(&core).sessions.active().unwrap().id, left);
                assert!(lock(&core).route == Route::Terminal);
                root.update(cx, |r, cx| {
                    r.handle(UiCommand::SetToolbarPage(ToolbarPage::ExtraKeys), cx);
                });
                w.draw(cx).clear(cx);
                check_selection_edges(&root, w, cx);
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
                // В сеансе идёт программа, поэтому крестик спрашивает. «В фон» только прячет панель.
                lock(&core).sessions.by_id_mut(right).unwrap().shell_name = "Arch".into();
                touch(Ended, close_x, header.1);
                let pane = lock(&core).panes.as_ref().unwrap().pane_for_session(right).unwrap();
                root.update(cx, |root, cx| {
                    assert_eq!(root.modal, ModalState::ConfirmClose(right));
                    root.handle(UiCommand::ClosePane(pane), cx);
                    assert_eq!(root.modal, ModalState::None);
                });
                w.draw(cx).clear(cx);
                assert_eq!(lock(&core).panes.as_ref().unwrap().count(), 1);
                assert_eq!(lock(&core).sessions.len(), 2);
                assert_eq!(lock(&core).sessions.active().unwrap().id, left);

                // Reopen the hidden session below the active one. The same channel and
                // the existing scrollback must survive, with no new shell being started.
                lock(&core)
                    .sessions
                    .by_id_mut(right)
                    .unwrap()
                    .feed(b"saved output");
                // Язычок у края открывает список, оттуда меню сеанса ставит его под активный.
                let mid = w.viewport_size().height.as_f32() * 0.5;
                tap(9., mid, w, cx);
                assert!(root.read(cx).drawer_open);
                root.update(cx, |root, cx| {
                    root.handle(UiCommand::OpenSessionMenu(right), cx);
                    let place = UiCommand::PlaceSession {
                        pane_id: root.props().focused_pane_id,
                        orientation: SplitOrientation::Vertical,
                        session: Some(right),
                    };
                    root.handle(place, cx);
                });
                w.draw(cx).clear(cx);
                let scale = w.scale_factor();
                assert!(!root.read(cx).drawer_open);
                let (rows, _) = lock(&core).panes.as_ref().unwrap().layout(b);
                assert_eq!(rows.len(), 2);
                assert!(rows[1].rect.y > rows[0].rect.y);
                assert_eq!(lock(&core).sessions.len(), 2);
                assert_eq!(lock(&core).sessions.active().unwrap().id, right);
                assert!(lock(&core)
                    .sessions
                    .active()
                    .unwrap()
                    .parser
                    .screen()
                    .contents()
                    .contains("saved output"));
                lock(&core).commit_text("x");
                assert_eq!(right_rx.try_recv().unwrap(), b"x");
                let snapshot = root.read(cx).props();
                let focused = snapshot.focused_pane_id;
                assert_eq!(snapshot.sessions[1].pane_id, Some(focused));
                let b = *bounds.lock().unwrap();
                for phase in [Started, Ended] {
                    w.dispatch_event(
                        PlatformInput::Touch(TouchEvent {
                            id: TouchId(2),
                            phase,
                            position: point(px(b.x + 45.), px(b.y + 15.)),
                            predicted_position: None,
                            force: None,
                        }),
                        cx,
                    );
                    w.draw(cx).clear(cx);
                }
                assert!(root.read(cx).drawer_open);
                assert_eq!(lock(&core).sessions.active().unwrap().id, left);
                root.update(cx, |r, cx| r.handle(UiCommand::SwapWithActive(right), cx));
                assert!(!root.read(cx).drawer_open);
                assert_eq!(
                    lock(&core).panes.as_ref().unwrap().session_of(focused),
                    Some(left)
                );
                assert_eq!(lock(&core).sessions.active().unwrap().id, right);
                root.update(cx, |r, cx| {
                    r.handle(
                        UiCommand::PlaceSession {
                            pane_id: focused,
                            orientation: SplitOrientation::Vertical,
                            session: Some(left),
                        },
                        cx,
                    )
                });
                assert_eq!(lock(&core).panes.as_ref().unwrap().count(), 2);
                assert_eq!(lock(&core).sessions.len(), 2);

                // Expanding a non-focused pane preserves the other session for reuse.
                root.update(cx, |r, cx| r.handle(UiCommand::ShowOnly(left), cx));
                w.draw(cx).clear(cx);
                assert_eq!(root.read(cx).props().pane_count, 1);
                assert_eq!(lock(&core).sessions.active().unwrap().id, left);
                assert_eq!(lock(&core).sessions.len(), 2);
                assert_eq!(root.read(cx).props().focused_pane_id, focused);
                root.update(cx, |r, cx| {
                    r.handle(
                        UiCommand::SplitPane {
                            pane_id: focused,
                            orientation: SplitOrientation::Horizontal,
                        },
                        cx,
                    )
                });
                w.draw(cx).clear(cx);
                assert_eq!(
                    root.read(cx).modal,
                    ModalState::ChooseSplit {
                        pane_id: focused,
                        orientation: SplitOrientation::Horizontal,
                    }
                );
                root.update(cx, |r, cx| r.handle(UiCommand::CancelModal, cx));
                assert_eq!(root.read(cx).props().pane_count, 1);
                root.update(cx, |r, _| r.own_keyboard = true);
                assert_eq!(lock(&core).sessions.active().unwrap().id, left);
                root.update(cx, |r, cx| {
                    r.handle(
                        UiCommand::SplitPane {
                            pane_id: focused,
                            orientation: SplitOrientation::Horizontal,
                        },
                        cx,
                    );
                });
                w.draw(cx).clear(cx);
                // The first chooser item is the background session, above "New".
                let item = w
                    .rendered_scene()
                    .quads
                    .iter()
                    .filter(|q| {
                        q.background.as_solid() == Some(ThemePalette::dark().surface2)
                            && q.bounds.size.width.0 / scale > 230.
                            && q.bounds.size.height.0 / scale >= 39.
                    })
                    .min_by(|a, b| a.bounds.origin.y.0.total_cmp(&b.bounds.origin.y.0))
                    .expect("background session in chooser");
                let tx = (item.bounds.origin.x.0 + item.bounds.size.width.0 / 2.) / scale;
                let ty = (item.bounds.origin.y.0 + item.bounds.size.height.0 / 2.) / scale;
                tap(tx, ty, w, cx);
                assert_eq!(root.read(cx).modal, ModalState::None);
                assert_eq!(lock(&core).sessions.len(), 2);
                assert_eq!(lock(&core).sessions.active().unwrap().id, right);
                let (columns, _) = lock(&core).panes.as_ref().unwrap().layout(b);
                assert_eq!(columns.len(), 2);
                assert!(columns[1].rect.x > columns[0].rect.x);
                root.update(cx, |r, cx| {
                    r.handle(UiCommand::SetToolbarPage(ToolbarPage::Macros), cx)
                });
                w.draw(cx).clear(cx);
                // Two completed taps and a held third touch, even over a selection handle.
                let area = columns[1].rect;
                let (x, y) = (area.x + area.w / 2., area.y + area.h / 2.);
                let touch = |phase, x, y, w: &mut Window, cx: &mut App| {
                    w.dispatch_event(
                        PlatformInput::Touch(TouchEvent {
                            id: TouchId(41),
                            phase,
                            position: point(px(x), px(y)),
                            predicted_position: None,
                            force: None,
                        }),
                        cx,
                    );
                    w.draw(cx).clear(cx);
                };
                for cancel in [true, false] {
                    tap(x, y, w, cx);
                    tap(x, y, w, cx);
                    touch(Started, x, y, w, cx);
                    assert!(root.read(cx).radial.is_none());
                    // This synchronous test blocks the UI loop, so the first move delivers the deadline.
                    std::thread::sleep(radial::HOLD);
                    touch(Moved, x, y, w, cx);
                    let ring = root
                        .read(cx)
                        .radial
                        .as_ref()
                        .expect("third touch opens wheel");
                    let (rx, ry) = (ring.cx, ring.cy);
                    assert!(!root.read(cx).props().has_selection);
                    touch(Moved, rx, ry - 96., w, cx);
                    assert_eq!(root.read(cx).radial.as_ref().unwrap().sel, Some(0));
                    // The actual release point wins, even without a final move event.
                    touch(Ended, rx, if cancel { ry } else { ry - 96. }, w, cx);
                    assert!(root.read(cx).radial.is_none());
                    if cancel {
                        assert!(!lock(&core).player.is_playing());
                        assert!(right_rx.try_recv().is_err());
                    } else {
                        assert_eq!(right_rx.recv_timeout(Duration::from_secs(2)).unwrap(), [3]);
                    }
                }
                // The taps opened our own keyboard: with a split it pushes the panes up instead of hiding the lower one.
                w.draw(cx).clear(cx);
                assert!(crate::softkeys::shown());
                // The toolbar is not under the keyboard, so the panes end right above the keys and their panel.
                let gap = w.viewport_size().height.as_f32() - crate::softkeys::height(false) - crate::softpanel::height(&lock(&core), false) - bounds.lock().unwrap().bottom();
                assert!((-1. ..=8.).contains(&gap), "{gap}");
                root.update(cx, |r, _| r.set_keyboard(false));
                // A just-executed macro can still be highlighted in the last scene.
                root.update(cx, |r, cx| r.handle(UiCommand::StopMacros, cx));
                w.draw(cx).clear(cx);
                let pill = w
                    .rendered_scene()
                    .quads
                    .iter()
                    .filter(|q| {
                        q.background.as_solid() == Some(ThemePalette::dark().surface2)
                            && (q.corner_radii.top_left.0 / scale - 14.).abs() < 0.1
                            && q.bounds.size.width.0 / scale >= 63.
                            && q.bounds.origin.y.0 / scale > b.bottom() - 1.
                    })
                    .min_by_key(|q| (q.bounds.origin.x.0 as u32, q.bounds.origin.y.0 as u32))
                    .expect("visible macro button");
                let mx = (pill.bounds.origin.x.0 + pill.bounds.size.width.0 / 2.) / scale;
                let my = (pill.bounds.origin.y.0 + pill.bounds.size.height.0 / 2.) / scale;
                let hold = |phase, x, y, w: &mut Window, cx: &mut App| {
                    w.dispatch_event(
                        PlatformInput::LongPress(gpui::LongPressEvent {
                            phase,
                            start_position: point(px(mx), px(my)),
                            position: point(px(x), px(y)),
                        }),
                        cx,
                    );
                    w.draw(cx).clear(cx);
                };
                // Долгое нажатие обычного макроса открывает его для правки и ничего не печатает.
                hold(Started, mx, my, w, cx);
                hold(Ended, mx, my, w, cx);
                assert!(lock(&core).editor.take().is_some_and(|e| e.page == macro_editor::Page::Edit && e.index == 0));
                assert!(right_rx.try_recv().is_err());
                let mut held = (**lock(&core).macros()).clone();
                held.items[0].mode = macros::Mode::Hold;
                lock(&core).set_macros(false, held);
                root.update(cx, |r, cx| {
                    r.sync_route();
                    cx.notify();
                });
                w.draw(cx).clear(cx);
                hold(Started, mx, my, w, cx);
                assert!(root.read(cx).props().macros[0].active);
                hold(Cancelled, mx, my - 100., w, cx);
                assert!(!root.read(cx).props().macros[0].active);
                while right_rx.try_recv().is_ok() {}
                tap(mx, my, w, cx);
                assert_eq!(right_rx.recv_timeout(Duration::from_secs(2)).unwrap(), [3]);
                // A loop can also be stopped without scrolling back to its button.
                root.update(cx, |r, cx| {
                    r.handle(UiCommand::Macro(0, Trigger::Tap), cx);
                    r.handle(UiCommand::StopMacros, cx);
                    assert!(!lock(&core).player.is_playing());
                });
                while right_rx.try_recv().is_ok() {}
                w.draw(cx).clear(cx);
                // The manager must cover the terminal, including taps and hardware input.
                let plus = w
                    .rendered_scene()
                    .quads
                    .iter()
                    .filter(|q| {
                        q.background.as_solid() == Some(ThemePalette::dark().surface2)
                            && q.bounds.origin.y.0 / scale > b.bottom() - 1.
                            && (q.bounds.size.width.0 / scale - 46.).abs() < 0.1
                    })
                    .min_by_key(|q| q.bounds.origin.y.0 as u32)
                    .expect("add macro");
                let x = (plus.bounds.origin.x.0 + plus.bounds.size.width.0 / 2.) / scale;
                let y = (plus.bounds.origin.y.0 + plus.bounds.size.height.0 / 2.) / scale;
                tap(x, y, w, cx);
                {
                    let mut c = lock(&core);
                    assert!(c.route == Route::Macro);
                    assert!(c.hardware_key(&keys::Key { code: 19, ..Default::default() }));
                    c.ime_event(ImeEvent::Direct("stale".into()));
                    assert!(right_rx.try_recv().is_err());
                }
                root.update(cx, |r, cx| {
                    r.handle(UiCommand::EditMacros(macro_editor::Action::Back), cx)
                });
                assert!(lock(&core).route == Route::Terminal);
            })
            .unwrap();
    });
}

#[test]
fn reuse_session_at_capacity_and_reject_invalid_placements() {
    let mut sessions = SessionManager::new();
    let first = sessions.add_session(24, 80, 100).unwrap();
    let others: Vec<_> = (1..session::MAX_SESSIONS)
        .map(|_| sessions.add_session_inactive(24, 80, 100).unwrap())
        .collect();
    let core = test_core(
        sessions,
        PaneManager::new(first),
        Arc::new(Mutex::new(SplitRect::new(0., 0., 360., 640.))),
    );
    let mut root = Root::new(core.clone());
    let right = SplitOrientation::Horizontal;
    root.request_split(0, right);
    assert_eq!(
        root.modal,
        ModalState::ChooseSplit {
            pane_id: 0,
            orientation: right
        }
    );
    root.place_session(0, right, Some(others[0]));
    let focused = root.props().focused_pane_id;
    assert_ne!(focused, 0);
    root.request_split(0, right);
    assert_eq!(root.props().focused_pane_id, focused);
    root.place_session(0, right, Some(others[1]));
    assert_eq!(
        lock(&core).panes.as_ref().unwrap().tree.leaf_ids(),
        [0, 2, focused]
    );
    for (pane, sid) in [(0, first), (0, u64::MAX), (88, others[2])] {
        root.place_session(pane, right, Some(sid));
    }
    lock(&core).config.split_screen_disabled = true;
    root.place_session(0, right, Some(others[2]));
    assert_eq!(root.props().pane_count, 3);
    lock(&core).config.split_screen_disabled = false;
    root.place_session(0, right, Some(others[2]));
    root.place_session(0, right, Some(others[3]));
    assert_eq!(root.props().pane_count, MAX_PANES);
    assert_eq!(lock(&core).sessions.active().unwrap().id, others[2]);
    assert_eq!(lock(&core).sessions.len(), session::MAX_SESSIONS);
}

#[test]
fn macro_uses_original_session_and_cancels_delays_on_release() {
    let mut sessions = SessionManager::new();
    let left = sessions.add_session(24, 80, 100).unwrap();
    let right = sessions.add_session_inactive(24, 80, 100).unwrap();
    let mut pipe = |id| {
        let (tx, rx) = std::sync::mpsc::channel();
        let s = sessions.by_id_mut(id).unwrap();
        s.running = true;
        s.writer_tx = Some(tx);
        rx
    };
    let a = pipe(left);
    let b = pipe(right);
    let core = test_core(
        sessions,
        PaneManager::new(left),
        Arc::new(Mutex::new(SplitRect::new(0., 0., 360., 640.))),
    );
    let mut book = macros::Book::default();
    book.items[0].steps = serde_json::from_value(serde_json::json!([
        {"t":"text","s":"x"},{"t":"delay","ms":80},
        {"t":"key","k":"CTRL","a":"down"},{"t":"key","k":"C"},
        {"t":"key","k":"CTRL","a":"up"},{"t":"key","k":"A"}
    ]))
    .unwrap();
    book.items[0].mode = macros::Mode::Hold;
    lock(&core).config.macros = book.into();
    let wait = Duration::from_secs(2);
    macro_player::start(&core, 0, Trigger::Once);
    assert_eq!(a.recv_timeout(wait).unwrap(), b"x");
    lock(&core).sessions.switch_to_id(right);
    assert_eq!(a.recv_timeout(wait).unwrap(), [3]);
    assert_eq!(a.recv_timeout(wait).unwrap(), b"a");
    assert!(b.try_recv().is_err());
    // Последняя клавиша приходит чуть раньше, чем запуск отмечен законченным. Касание до этого значит «стоп».
    let deadline = std::time::Instant::now() + wait;
    while lock(&core).player.active(0) {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    macro_player::start(&core, 0, Trigger::Hold);
    assert_eq!(b.recv_timeout(wait).unwrap(), b"x");
    macro_player::start(&core, 0, Trigger::Release);
    assert!(b.recv_timeout(Duration::from_millis(180)).is_err());
    assert!(!lock(&core).player.active(0));
}

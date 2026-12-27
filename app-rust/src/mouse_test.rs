//! Настоящая мышь и клавиатура в терминале, без телефона.
use super::*;
use gpui::{point, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollDelta, ScrollEvent};
use std::sync::{atomic::Ordering, mpsc::Receiver};

fn terminal(rows: u16, cols: u16) -> (Shared, Receiver<Vec<u8>>) {
    let mut sessions = SessionManager::new();
    let id = sessions.add_session(rows, cols, 100).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let session = sessions.active_mut().unwrap();
    (session.running, session.writer_tx) = (true, Some(tx));
    let bounds = Arc::new(Mutex::new(SplitRect::new(0., 0., 360., 640.)));
    (split_test::test_core(sessions, PaneManager::new(id), bounds), rx)
}

fn sent(rx: &Receiver<Vec<u8>>) -> String {
    rx.try_iter().map(|b| String::from_utf8(b).unwrap().replace('\x1b', "^")).collect()
}

#[test]
fn mouse_selects_clicks_and_scrolls() {
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let out = done.clone();
    let platform = gpui::bench_platform(None, Arc::new(gpui::NoopTextSystem));
    Application::with_platform(platform_wrap::TerminalPlatform::wrap(platform)).run(move |cx| {
        let (core, rx) = terminal(24, 80);
        let model = core.clone();
        let window = cx.open_window(Default::default(), move |_, cx| cx.new(|_| Root::new(model))).unwrap();
        let window: gpui::AnyWindowHandle = window.into();
        window
            .update(cx, |_, w, cx| {
                w.draw(cx).clear(cx);
                lock(&core).sessions.active_mut().unwrap().feed(b"\x1b[2J\x1b[Hone two\r\nthree");
                w.draw(cx).clear(cx);
                let b = *lock(&core).split_bounds.lock().unwrap();
                let mods = |shift| gpui::Modifiers { shift, ..Default::default() };
                let mut last = MouseButton::Left;
                // Действие, точка от угла терминала, кнопка: одно событие и кадр после него.
                let mut send = |what: &str, x: f32, y: f32, shift: bool| {
                    let position = point(px(b.x + x), px(b.y + y));
                    let modifiers = mods(shift);
                    let (kind, rest) = what.split_once(' ').unwrap_or((what, ""));
                    let mut words = rest.split(' ');
                    match words.next() {
                        Some("right") => last = MouseButton::Right,
                        Some("middle") => last = MouseButton::Middle,
                        Some("left") => last = MouseButton::Left,
                        _ => {}
                    }
                    let click_count = words.next().and_then(|n| n.parse().ok()).unwrap_or(1);
                    let button = last;
                    let event = match kind {
                        "down" => PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count, first_mouse: false }),
                        "up" => PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count }),
                        "drag" => PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: Some(button), modifiers }),
                        "move" => PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }),
                        "wheel" => PlatformInput::Scroll(ScrollEvent {
                            position,
                            delta: ScrollDelta::Lines(point(0., y - 100.)),
                            modifiers,
                            ..Default::default()
                        }),
                        _ => panic!("{kind}"),
                    };
                    w.dispatch_event(event, cx);
                    w.draw(cx).clear(cx);
                };
                let picked = || lock(&core).sessions.active_mut().unwrap().selected_text();
                let feed = |bytes: &[u8]| lock(&core).sessions.active_mut().unwrap().feed(bytes);

                // Выделение с первой строки не прокручивает историю.
                send("down left", 5., 5., false);
                assert_eq!(picked(), "");
                send("drag", 60., 5., false);
                let some = picked();
                assert!(!some.is_empty() && "one two".starts_with(some.trim_end()), "{some:?}");
                send("up left", 60., 5., false);
                assert_eq!(picked(), some, "после отпускания выделение остаётся");
                send("move", 200., 90., false);
                assert_eq!(picked(), some);
                // Щелчок снимает выделение, двойной берёт слово, тройной — строку.
                send("down left", 5., 5., false);
                send("up left", 5., 5., false);
                assert_eq!(picked(), "");
                send("down left 2", 5., 5., false);
                assert_eq!(picked(), "one");
                send("up left 2", 5., 5., false);
                send("down left 3", 5., 5., false);
                assert_eq!(picked().trim_end(), "one two");
                send("up left 3", 5., 5., false);
                assert_eq!(sent(&rx), "");

                // Программа с мышью получает кнопки, движение и колесо.
                feed(b"\x1b[?1003h\x1b[?1006h");
                send("down right", 5., 5., false);
                send("drag", 200., 5., false);
                send("up right", 200., 5., false);
                let got = sent(&rx);
                assert!(got.starts_with("^[<2;1;1M^[<34;") && got.ends_with(";1m"), "{got}");
                send("move", 5., 5., false);
                send("move", 5.5, 5., false);
                assert_eq!(sent(&rx), "^[<35;1;1M", "об одной ячейке сообщают один раз");
                send("wheel", 5., 103., false);
                send("wheel", 5., 94., false);
                let got = sent(&rx);
                assert!(got.starts_with("^[<64;1;") && got.matches("[<65;").count() == 2, "{got}");
                // С Shift текст выделяется и здесь.
                send("down left", 5., 5., true);
                send("drag", 60., 5., true);
                send("up left", 60., 5., true);
                assert!(!picked().is_empty());
                assert_eq!(sent(&rx), "");
                feed(b"\x1b[?1003l\x1b[?1006l");

                // Программа на весь экран без мыши получает стрелки.
                feed(b"\x1b[?1049h");
                send("wheel", 5., 103., false);
                feed(b"\x1b[?1h");
                send("wheel", 5., 99., false);
                assert_eq!(sent(&rx), "^[A^[A^[A^OB");
                out.store(true, Ordering::SeqCst);
            })
            .unwrap();
        cx.quit();
    });
    assert!(done.load(Ordering::SeqCst));
}

#[test]
fn physical_keys_become_terminal_bytes() {
    let (core, rx) = terminal(24, 80);
    let press = |code: i32, ch: char, mods: &str| {
        let has = |m| mods.contains(m);
        let key = keys::Key { code, unicode: ch as i32, ctrl: has('c'), alt: has('a'), shift: has('s'), ..Default::default() };
        let used = lock(&core).hardware_key(&key);
        (used, sent(&rx))
    };
    for (code, ch, mods, want) in [
        (29, 'a', "", "a"),
        (29, 'A', "s", "A"),
        (29, 'ф', "", "ф"),
        (31, 'c', "c", "\u{3}"),
        (31, 'с', "c", "\u{3}"),
        (52, 'x', "a", "^x"),
        (66, '\n', "", "\r"),
        (66, '\n', "a", "^\r"),
        (67, '\0', "", "\u{7f}"),
        (67, '\0', "c", "\u{8}"),
        (67, '\0', "a", "^\u{7f}"),
        (111, '\0', "", "^"),
        (61, '\t', "", "\t"),
        (61, '\t', "s", "^[Z"),
        (19, '\0', "", "^[A"),
        (22, '\0', "c", "^[1;5C"),
        (135, '\0', "", "^[15~"),
        (62, ' ', "", " "),
    ] {
        assert_eq!(press(code, ch, mods), (true, want.to_owned()), "{code} {ch:?} {mods}");
    }
    assert_eq!(press(85, '\0', ""), (false, String::new()), "медиаклавиши остаются Android");
}

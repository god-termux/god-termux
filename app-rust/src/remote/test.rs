//! Настоящий сервер на свободном порту и запросы к нему, как от страницы.
use super::*;
use crate::{session::SessionManager, split::{PaneManager, SplitRect}, split_test::test_core};
use std::{
    io::{BufRead, Write},
    sync::mpsc::{channel, Receiver},
};

const KEY: &str = "abcd-efgh-2345";

struct Stand {
    core: Shared,
    server: Arc<Server>,
    port: u16,
    typed: Receiver<Vec<u8>>,
}

impl Drop for Stand {
    fn drop(&mut self) {
        self.server.stop();
    }
}

fn stand() -> Stand {
    let mut sessions = SessionManager::new();
    let id = sessions.add_session(5, 40, 100).unwrap();
    sessions.add_session_inactive(5, 40, 100).unwrap();
    let (tx, typed) = channel();
    let s = sessions.by_id_mut(id).unwrap();
    (s.running, s.writer_tx) = (true, Some(tx));
    s.feed(b"hello\r\n$ ");
    let core = test_core(sessions, PaneManager::new(id), Arc::new(Mutex::new(SplitRect::new(0., 0., 360., 640.))));
    let server = Server::start(&core, Settings { on: true, key: KEY.into(), ..Default::default() }).unwrap();
    lock(&core).remote.server = Some(server.clone());
    let port = server.listener.local_addr().unwrap().port();
    Stand { core, server, port, typed }
}

fn connect(port: u16) -> BufReader<TcpStream> {
    let s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    BufReader::new(s)
}

/// Первая строка ответа и его тело.
fn ask(port: u16, start: &str, headers: &str, body: &str) -> (String, String) {
    let mut s = connect(port);
    write!(s.get_mut(), "{start} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    answer(&mut s)
}

impl Stand {
    fn connect(&self) -> BufReader<TcpStream> {
        connect(self.port)
    }

    fn ask(&self, start: &str, headers: &str, body: &str) -> (String, String) {
        ask(self.port, start, headers, body)
    }

    fn act(&self, view: u64, ops: Value) -> Value {
        let body = json!({"view": view, "all": ops}).to_string();
        let (status, body) = self.ask("POST /api/do", &format!("Authorization: Bearer {KEY}\r\n"), &body);
        assert!(status.contains("200"), "{status} {body}");
        serde_json::from_str(&body).unwrap()
    }

    fn open(&self) -> Page {
        let mut s = self.connect();
        write!(s.get_mut(), "GET /api/stream HTTP/1.1\r\nHost: localhost:{}\r\nAuthorization: Bearer {KEY}\r\n\r\n", self.port).unwrap();
        assert!(head(&mut s).contains("200"));
        let mut page = Page { from: s, view: 0 };
        page.view = page.next().unwrap()["view"].as_u64().unwrap();
        page
    }

    fn size(&self) -> (u16, u16) {
        lock(&self.core).sessions.get(0).unwrap().parser.screen().size()
    }
}

fn head(s: &mut impl BufRead) -> String {
    let mut all = String::new();
    while !all.ends_with("\r\n\r\n") && s.read_line(&mut all).unwrap() > 0 {}
    all
}

fn answer(s: &mut impl BufRead) -> (String, String) {
    let head = head(s);
    let length = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0; length];
    s.read_exact(&mut body).unwrap();
    (head.lines().next().unwrap_or_default().into(), String::from_utf8(body).unwrap())
}

struct Page {
    from: BufReader<TcpStream>,
    view: u64,
}

impl Page {
    /// Следующий кусок потока, `None` после обрыва.
    fn next(&mut self) -> Option<Value> {
        let mut line = String::new();
        if self.from.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let mut body = vec![0; usize::from_str_radix(line.trim(), 16).unwrap() + 2];
        self.from.read_exact(&mut body).ok()?;
        Some(serde_json::from_slice(&body).unwrap())
    }

    /// Ждёт кусок, в котором есть то, что нужно.
    fn until<T>(&mut self, mut found: impl FnMut(&Value) -> Option<T>) -> T {
        for _ in 0..50 {
            let news = self.next().expect("поток оборвался");
            if let Some(found) = found(&news) {
                return found;
            }
        }
        panic!("не дождались");
    }
}

/// Сервер отвечает из другого потока.
fn soon(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..500 {
        if ready() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("{what}");
}

#[test]
fn nothing_runs_until_it_is_turned_on() {
    assert!(!crate::state::Ui::default().web.on && !crate::state::Ui::default().web.wifi);
    let core = test_core(SessionManager::new(), PaneManager::new(1), Arc::new(Mutex::new(SplitRect::new(0., 0., 1., 1.))));
    start(&core);
    assert!(lock(&core).remote.server.is_none() && lock(&core).ui.web.key.is_empty());
}

#[test]
fn keys_are_random_and_forgive_only_the_spelling() {
    let (mut a, mut b) = (Settings::default(), Settings::default());
    a.renew().unwrap();
    b.renew().unwrap();
    assert!(a.key != b.key && a.key.len() == 14 && (20000..40000).contains(&a.port), "{}", a.key);
    let web = Settings { key: KEY.into(), ..Default::default() };
    assert!(web.opens(KEY) && web.opens("ABCDEFGH2345"));
    for wrong in ["", "-", "abcd", "abcd-efgh-2346", "abcd-efgh-23455"] {
        assert!(!web.opens(wrong), "{wrong}");
    }
    assert!(!Settings::default().opens(""));
}

#[test]
fn without_the_key_only_the_page_itself_opens() {
    let s = stand();
    for (path, text) in [("/", "<title>"), ("/page.js", "'use strict'"), ("/page.css", ":root")] {
        let (status, body) = s.ask(&format!("GET {path}"), "", "");
        assert!(status.contains("200") && body.contains(text), "{path} {status}");
        assert!(!body.contains(KEY));
    }
    thread::scope(|all| {
        for (start, headers) in [
            ("GET /api/stream", ""),
            ("GET /font", ""),
            ("POST /api/do", "Authorization: Bearer abcd-efgh-2346\r\n"),
            ("GET /nothing", ""),
        ] {
            let port = s.port;
            all.spawn(move || assert!(ask(port, start, headers, "").0.contains("401"), "{start}"));
        }
    });
    // Чужой сайт: своё имя в Host или свой адрес в Origin. Даже верный ключ не помогает.
    let key = format!("Authorization: Bearer {KEY}\r\n");
    assert!(s.ask("POST /api/do", &format!("{key}Origin: http://evil.example\r\n"), "").0.contains("403"));
    let mut foreign = s.connect();
    write!(foreign.get_mut(), "GET / HTTP/1.1\r\nHost: evil.example\r\n\r\n").unwrap();
    assert!(answer(&mut foreign).0.contains("403"));
    assert!(s.typed.try_recv().is_err());
}

#[test]
fn the_page_shows_the_terminal_and_types_into_it() {
    let s = stand();
    let mut page = s.open();
    let first = page.next().unwrap();
    assert_eq!(first["tabs"].as_array().unwrap().len(), 2);
    assert_eq!(first["look"]["colors"]["term-bg"], "#000000");
    assert_eq!(first["screen"]["lines"]["0"], json!([0, ["hello", -1, -1, 0]]));
    assert_eq!(first["screen"]["rest"]["cursor"], json!([1, 2]));

    s.act(page.view, json!([
        {"do": "text", "text": "ls\n"},
        {"do": "key", "key": "c", "ctrl": true},
        {"do": "key", "key": "TAB", "shift": true},
        {"do": "paste", "text": "a\nb"},
    ]));
    assert_eq!(s.typed.try_iter().collect::<Vec<_>>(), [&b"ls\r"[..], b"\x03", b"\x1b[Z", b"a\rb"]);

    // Приходит только то, что изменилось.
    {
        let mut c = lock(&s.core);
        c.sessions.get_mut(0).unwrap().feed(b"ls\r\nfile");
        c.repaint();
    }
    let lines = page.until(|news| news["screen"]["lines"].as_object().filter(|l| !l.is_empty()).cloned());
    assert_eq!(lines.keys().collect::<Vec<_>>(), ["1", "2"]);
}

#[test]
fn the_terminal_takes_the_size_of_the_browser_and_gives_it_back() {
    let s = stand();
    let page = s.open();
    s.act(page.view, json!([{"do": "size", "rows": 30, "cols": 100}]));
    assert_eq!(s.size(), (30, 100));
    let held = || lock(&s.core).sessions.get(0).unwrap().held;
    assert_eq!(held(), Some(page.view));
    // Печатают на телефоне — размер снова его, печатают в браузере — опять здешний.
    lock(&s.core).send_input(b"x");
    assert_eq!(held(), None);
    lock(&s.core).sessions.get_mut(0).unwrap().resize(5, 40);
    s.act(page.view, json!([{"do": "text", "text": "y"}]));
    assert_eq!((held(), s.size()), (Some(page.view), (30, 100)));
    drop(page);
    soon("страница закрыта, а размер занят", || held().is_none());
    assert!(!lock(&s.core).remote.watched());
}

#[test]
fn tabs_are_switched_renamed_and_closed() {
    let s = stand();
    let mut page = s.open();
    page.next();
    let second = lock(&s.core).sessions.get(1).unwrap().id;
    s.act(page.view, json!([{"do": "open", "tab": second}, {"do": "rename", "tab": second, "name": " two "}]));
    page.until(|news| (news["screen"]["tab"] == second).then_some(()));
    assert_eq!(lock(&s.core).sessions.get(1).unwrap().display_name(), "two");
    // На телефоне остаётся своя вкладка.
    assert_eq!(lock(&s.core).sessions.active_index(), 0);
    s.act(page.view, json!([{"do": "close", "tab": second}]));
    page.until(|news| (news["screen"]["tab"].as_u64()? != second).then_some(()));
    assert_eq!(lock(&s.core).sessions.len(), 1);
}

#[test]
fn history_is_scrolled_only_on_the_page() {
    let s = stand();
    let mut page = s.open();
    page.next();
    let feed = |text: String| {
        let mut c = lock(&s.core);
        c.sessions.get_mut(0).unwrap().feed(text.as_bytes());
        c.repaint();
    };
    feed((0..30).map(|i| format!("\r\nline {i}")).collect());
    page.until(|news| news["screen"]["lines"]["4"].to_string().contains("line 29").then_some(()));
    s.act(page.view, json!([{"do": "wheel", "lines": 10, "row": 0, "col": 0}]));
    let top = page.until(|news| (news["screen"]["rest"]["offset"] == 10).then(|| news["screen"]["lines"]["0"].to_string()));
    assert!(top.contains("line 15"), "{top}");
    assert_eq!(lock(&s.core).sessions.get(0).unwrap().parser.screen().scrollback(), 0);
    // Новый вывод не сдвигает то, что читают.
    feed("\r\nmore\r\nmore".into());
    page.until(|news| {
        assert!(news["screen"]["lines"].as_object().is_none_or(|l| l.is_empty()), "{news}");
        (news["screen"]["rest"]["offset"] == 12).then_some(())
    });
}

#[test]
fn turning_it_off_disconnects_every_page_and_frees_the_port() {
    let s = stand();
    let mut page = s.open();
    page.next();
    s.server.stop();
    while page.next().is_some() {}
    let again = Server::start(&s.core, Settings { port: s.port, key: KEY.into(), ..Default::default() }).unwrap();
    again.stop();
    soon("страницы остались", || s.server.hub().streams.is_empty());
}

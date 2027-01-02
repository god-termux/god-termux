//! Настоящий сокет и запросы к нему, как от мода.
use super::*;
use crate::{session::SessionManager, split::{PaneManager, SplitRect}, split_test::test_core};
use std::{
    io::{BufRead, Read, Write},
    sync::mpsc::{channel, Receiver},
};

struct Stand {
    core: Shared,
    server: Arc<Server>,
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
    static STANDS: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!("god-api-{}-{}.sock", std::process::id(), STANDS.fetch_add(1, Relaxed)));
    let server = Server::start(&core, "test", &path).unwrap();
    lock(&core).mod_host.pretend_server(server.clone());
    Stand { core, server, typed }
}

impl Stand {
    fn connect(&self) -> BufReader<UnixStream> {
        let s = UnixStream::connect(self.server.path()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        BufReader::new(s)
    }

    /// Первая строка ответа и его тело.
    fn ask(&self, start: &str, body: &str) -> (String, String) {
        let mut s = self.connect();
        write!(s.get_mut(), "{start} HTTP/1.1\r\nHost: god\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        answer(&mut s)
    }

    /// Поток: сначала заголовок, дальше куски.
    fn listen(&self, path: &str) -> Page {
        let mut s = self.connect();
        write!(s.get_mut(), "GET {path} HTTP/1.1\r\nHost: god\r\n\r\n").unwrap();
        assert!(head(&mut s).contains("200"));
        Page { from: s, view: 0 }
    }

    fn act(&self, view: u64, ops: Value) -> Value {
        let body = json!({"view": view, "all": ops}).to_string();
        let (status, body) = self.ask("POST /api/do", &body);
        assert!(status.contains("200"), "{status} {body}");
        serde_json::from_str(&body).unwrap()
    }

    fn open(&self) -> Page {
        let mut page = self.listen("/api/stream");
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
    from: BufReader<UnixStream>,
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
fn unknown_requests_change_nothing() {
    let s = stand();
    for (start, body, code) in [
        ("GET /", "", "404"),
        ("GET /api/do", "", "404"),
        ("POST /api/stream", "", "404"),
        ("GET /api/font", "", "404"),
        ("POST /api/do", "{}", "400"),
        ("POST /api/do", r#"{"all": [{"do": "dance"}]}"#, "400"),
        ("POST /api/app", r#"{"do": "page"}"#, "400"),
    ] {
        let (status, body) = s.ask(start, body);
        assert!(status.contains(code), "{start}: {status} {body}");
    }
    assert!(s.typed.try_recv().is_err());
}

#[test]
fn a_script_types_without_opening_a_view() {
    let s = stand();
    s.act(0, json!([{"do": "text", "text": "ls\n"}, {"do": "size", "rows": 9, "cols": 9}]));
    assert_eq!(s.typed.try_iter().collect::<Vec<_>>(), [b"ls\r"]);
    assert_eq!(s.size(), (5, 40));
    let id = lock(&s.core).sessions.get(0).unwrap().id;
    let (_, text) = s.ask("POST /api/do", &json!({"tab": id, "all": [{"do": "copy"}]}).to_string());
    assert!(text.contains("hello"), "{text}");
    assert_eq!(s.act(77, json!([{"do": "copy"}]))["error"], "view");
}

#[test]
fn a_mod_draws_its_page_and_hears_the_taps() {
    let s = stand();
    // Нажатие до того, как мод начал слушать, не теряется.
    s.server.tell(json!({"button": "early"}));
    let mut events = s.listen("/api/events");
    assert_eq!(events.next().unwrap(), json!({"button": "early"}));
    let page = json!({"do": "page", "cards": [[
        {"is": "title", "text": {"ru": "Адрес", "en": "Address"}},
        {"is": "text", "text": "ok", "tone": "ok"},
        {"is": "code", "text": "http://"},
        {"is": "button", "id": "a", "text": "A", "main": true},
        {"is": "switch", "id": "b", "text": "B", "on": false},
    ]]});
    assert!(s.ask("POST /api/app", &page.to_string()).0.contains("200"));
    assert_eq!(lock(&s.core).mod_host.cards("test")[0].len(), 5);
    s.server.tell(json!({"switch": "b", "on": true}));
    assert_eq!(events.next().unwrap(), json!({"switch": "b", "on": true}));
    s.server.stop();
    assert!(events.next().is_none());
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
    assert!(!lock(&s.core).mod_host.watched());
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
fn turning_it_off_ends_every_connection() {
    let s = stand();
    let mut page = s.open();
    page.next();
    s.server.stop();
    while page.next().is_some() {}
    soon("соединения остались", || s.server.hub().streams.is_empty());
    assert!(!s.server.path().exists());
}

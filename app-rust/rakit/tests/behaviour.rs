//! Поведение: указатель, формы, привязки, прокрутка, перезагрузка, рисование.
mod common;
use common::new_ui;
use rakit::input::Button;
use rakit::paint::{Draw, Fill, Item};
use rakit::style::Cursor;
use rakit::{Dir, DocId, ElementId, EventKind, Key, Ui, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

type Files = Arc<Mutex<HashMap<String, String>>>;

const FONT: &str = "@font-face { font-family: T; src: url(/f.ttf) }\nbody { margin: 0; font: 16px/20px T }\n";

struct Page {
    ui: Ui,
    doc: DocId,
    files: Files,
}

fn page(css: &str, body: &str) -> Page {
    page_with(css, body, |_| {})
}
fn page_with(css: &str, body: &str, ready: impl FnOnce(&mut Ui)) -> Page {
    let html = format!("<html><head><link rel=\"stylesheet\" href=\"p.css\"></head><body id=\"body\" data-model=\"m\">{body}</body></html>");
    let files: Files = Arc::new(Mutex::new([("p.html".to_string(), html), ("p.css".to_string(), format!("{FONT}{css}"))].into()));
    let mut ui = new_ui(400.0, 300.0);
    let shared = files.clone();
    let font = common::root().join("browser/fonts");
    let font = std::fs::read_dir(font).unwrap().map(|f| f.unwrap().path()).find(|p| p.extension().is_some_and(|e| e == "ttf")).unwrap();
    ui.set_loader(Box::new(move |p| match p {
        "/f.ttf" => std::fs::read(&font),
        p => shared.lock().unwrap().get(p).map(|t| t.clone().into_bytes()).ok_or(std::io::ErrorKind::NotFound.into()),
    }));
    ui.set("m", "n", 1.0);
    ready(&mut ui);
    let doc = ui.load("p.html").unwrap_or_else(|| panic!("{:?}", ui.take_diagnostics()));
    ui.update(0.0);
    let said: Vec<String> = ui.take_diagnostics().iter().map(|d| d.to_string()).collect();
    assert!(said.is_empty(), "{said:?}");
    Page { ui, doc, files }
}

impl Page {
    fn id(&self, id: &str) -> ElementId {
        self.ui.find(self.doc, id).unwrap_or_else(|| panic!("нет {id}"))
    }
    fn tap_down(&mut self, id: &str) {
        let (x, y) = self.middle(id);
        self.ui.set_pointer(1, true);
        self.ui.pointer_move(x, y);
        self.ui.pointer_button(Button::Primary, true);
    }
    fn css(&self, id: &str, name: &str) -> String {
        self.ui.computed(self.id(id), name).unwrap()
    }
    fn middle(&self, id: &str) -> (f32, f32) {
        let r = self.ui.bounds(self.id(id)).unwrap();
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }
    fn click(&mut self, id: &str) {
        let (x, y) = self.middle(id);
        self.press(x, y);
        self.ui.pointer_button(Button::Primary, false);
        self.ui.update(0.0);
    }
    fn press(&mut self, x: f32, y: f32) {
        self.ui.pointer_move(x, y);
        self.ui.pointer_button(Button::Primary, true);
        self.ui.update(0.0);
    }
    fn actions(&mut self) -> Vec<String> {
        let list = self.ui.take_actions();
        list.iter().map(|a| format!("{}({})", a.name, a.args.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(","))).collect()
    }
    fn kinds(&mut self) -> Vec<EventKind> {
        self.ui.take_events().iter().map(|e| e.kind).collect()
    }
    fn focus(&self) -> String {
        self.ui.focused_element().and_then(|e| self.ui.attribute(e, "id")).unwrap_or("").into()
    }
    fn val(&self, name: &str) -> String {
        self.ui.get("m", name).map_or("нет".into(), |v| v.to_string())
    }
}

#[test]
fn click_hover_and_active() {
    let mut p = page(
        "#a { width: 100px; height: 40px; color: #000 } #a:hover { color: #f00 } #a:active { color: #0f0 } #t { width: 50px; height: 50px; transform: rotate(45deg) }",
        "<button id=a data-on-click=\"go('x', n)\">A</button><div id=t></div><div id=off data-on-click=\"no()\"><button id=d disabled>D</button></div>",
    );
    let (x, y) = p.middle("a");
    p.ui.pointer_move(x, y);
    p.ui.update(0.0);
    assert_eq!(p.css("a", "color"), "rgb(255, 0, 0)");
    p.press(x, y);
    assert_eq!(p.css("a", "color"), "rgb(0, 255, 0)");
    assert!(p.actions().is_empty());
    p.ui.pointer_button(Button::Primary, false);
    p.ui.update(0.0);
    assert_eq!(p.actions(), ["go(x,1)"]);
    assert_eq!(p.focus(), "a");
    // Отпустили в стороне: щелчка нет.
    p.press(x, y);
    p.ui.pointer_move(390.0, 290.0);
    p.ui.pointer_button(Button::Primary, false);
    assert!(p.actions().is_empty());
    // Отключённая кнопка не отдаёт щелчок и родителю.
    p.click("d");
    assert!(p.actions().is_empty());
    // Угол рамки повёрнутого квадрата пуст, а его вершина нет.
    let r = p.ui.bounds(p.id("t")).unwrap();
    let hit = |p: &Page, x, y| p.ui.element_at(x, y).and_then(|e| p.ui.attribute(e, "id").map(String::from));
    assert!((r.w - 70.71).abs() < 0.1);
    assert_ne!(hit(&p, r.x + 3.0, r.y + 3.0).as_deref(), Some("t"));
    assert_eq!(hit(&p, r.x + r.w / 2.0, r.y + 3.0).as_deref(), Some("t"));
}

#[test]
fn events_reach_listeners() {
    let mut p = page("", "<div id=box><input type=checkbox id=c><label id=l for=c>L</label></div>");
    let b = p.id("box");
    for k in [EventKind::Click, EventKind::Input, EventKind::Change, EventKind::Focus, EventKind::Blur] {
        p.ui.listen(b, k).unwrap();
    }
    p.click("c");
    assert_eq!(p.kinds().into_iter().filter(|k| *k != EventKind::Focus).collect::<Vec<_>>(), [EventKind::Click, EventKind::Input, EventKind::Change]);
    assert!(p.ui.query(p.doc, "#c:checked").is_some());
    p.click("l");
    assert!(p.ui.query(p.doc, "#c:checked").is_none(), "подпись щёлкает свой флажок");
}

#[test]
fn bound_controls_write_values() {
    let mut p = page_with(
        "#r { width: 216px; margin: 0 }",
        "<input type=checkbox id=c data-value=\"on\"><input type=range id=r data-value=\"vol\" min=0 max=10><input id=t data-value=\"name\"><p id=o>{{name}} {{vol}} {{on}}</p>",
        |ui| {
            ui.set("m", "on", false);
            ui.set("m", "vol", 5.0);
            ui.set("m", "name", "Ан");
        },
    );
    assert_eq!(p.ui.text(p.id("o")).unwrap(), "Ан 5 false");
    p.click("c");
    assert_eq!(p.val("on"), "true");
    // Ползунок идёт за указателем: ручка 16 px, ход 200 px.
    let r = p.ui.rect(p.id("r")).unwrap();
    p.press(r.x + 8.0 + 160.0, r.y + 8.0);
    assert_eq!(p.val("vol"), "8");
    p.ui.pointer_move(r.x - 50.0, r.y + 8.0);
    p.ui.update(0.0);
    assert_eq!(p.val("vol"), "0");
    p.ui.pointer_button(Button::Primary, false);
    p.ui.navigate(Dir::Right);
    assert_eq!(p.val("vol"), "1");
    p.ui.set_focus(Some(p.id("t")));
    p.ui.key(Key::End);
    p.ui.text_input("на");
    p.ui.update(0.0);
    assert_eq!((p.val("name"), p.ui.text(p.id("o")).unwrap()), ("Анна".into(), "Анна 1 true".into()));
}

#[test]
fn text_editing() {
    let mut p = page("", "<input id=t value=\"один два\"><input id=s type=password value=ab>");
    p.ui.listen(p.id("t"), EventKind::Input);
    p.ui.listen(p.id("t"), EventKind::Change);
    p.ui.set_focus(Some(p.id("t")));
    let text = |p: &Page| p.ui.value(p.id("t")).unwrap().to_string();
    p.ui.key(Key::End);
    p.ui.key(Key::Backspace);
    p.ui.key(Key::Home);
    p.ui.key(Key::Delete);
    assert_eq!(text(&p), "дин дв");
    p.ui.key(Key::SelectRight);
    p.ui.key(Key::SelectRight);
    assert_eq!(p.ui.selected_text(), "ди");
    p.ui.text_input("X\u{7}Y\n");
    assert_eq!(text(&p), "XYн дв");
    p.ui.key(Key::SelectAll);
    p.ui.text_input("ё");
    assert_eq!(text(&p), "ё");
    assert!(p.kinds().iter().all(|k| *k == EventKind::Input));
    p.ui.key(Key::Enter);
    assert_eq!(p.kinds(), [EventKind::Change]);
    assert!(p.ui.caret_rect().is_some());
    // Пароль нельзя скопировать, а рисуются точки.
    p.ui.set_focus(Some(p.id("s")));
    p.ui.key(Key::SelectAll);
    assert_eq!(p.ui.selected_text(), "");
    assert!(p.ui.focused_password());
    // Вставка посреди русских букв по байтам не ломает строку.
    p.ui.set_focus(Some(p.id("t")));
    p.ui.replace_text(1, 1, "z", 2, 2);
    assert!(text(&p).contains('z'));
}

#[test]
fn templates_lists_and_functions() {
    let seen = Arc::new(Mutex::new(0));
    let count = seen.clone();
    let item = |name: &str, n: f64| Value::Map(Arc::new([("name".to_string(), Value::from(name)), ("n".to_string(), Value::from(n))].into()));
    let mut p = page_with(
        ".big { width: 50px }",
        "<ul id=l><li data-for=\"i in items\" data-class-big=\"i.n > 1\" data-on-click=\"pick(i.name)\">{{i.name}}-{{twice(i.n)}}</li></ul><p id=q data-if=\"open\">Q</p>",
        |ui| {
            let twice = move |c: &rakit::bind::Call| {
                *count.lock().unwrap() += 1;
                if let Value::Num(n) = c.args[0] { Value::from(n * 2.0) } else { Value::Null }
            };
            ui.register("twice", Box::new(twice));
            ui.set("m", "items", Value::List(Arc::new(vec![item("a", 1.0), item("b", 2.0)])));
            ui.set("m", "open", false);
        },
    );
    let list = p.ui.query_all(p.doc, "li").unwrap();
    assert_eq!(list.iter().map(|e| p.ui.text(*e).unwrap()).collect::<Vec<_>>(), ["a-2", "b-4"]);
    assert_eq!(p.ui.query_all(p.doc, "li.big").unwrap(), [list[1]]);
    let r = p.ui.rect(list[1]).unwrap();
    p.press(r.x + 5.0, r.y + 5.0);
    p.ui.pointer_button(Button::Primary, false);
    assert_eq!(p.actions(), ["pick(b)"]);
    assert!(*seen.lock().unwrap() >= 2);
    assert!(p.ui.find(p.doc, "q").and_then(|e| p.ui.rect(e)).is_none());
    p.ui.set("m", "open", true);
    p.ui.set("m", "items", Value::List(Arc::new(vec![item("c", 3.0)])));
    p.ui.update(0.0);
    assert_eq!(p.ui.query_all(p.doc, "li").unwrap().len(), 1);
    assert!(p.ui.rect(p.id("q")).is_some());
}

#[test]
fn wheel_and_touch_scroll() {
    let mut p = page(
        "#s { height: 100px; overflow: auto } #s div { height: 50px }",
        "<div id=s><div id=a data-on-click=\"hit()\"></div><div></div><div></div><div></div><div id=z tabindex=0></div></div>",
    );
    let s = p.id("s");
    p.ui.pointer_move(20.0, 20.0);
    assert!(p.ui.wheel(0.0, 30.0));
    p.ui.wheel(0.0, 10.0);
    p.ui.update(0.0);
    assert_eq!(p.ui.scroll(s), Some((0.0, 40.0)));
    assert!(p.ui.wheel(0.0, 1000.0));
    assert!(!p.ui.wheel(0.0, 5.0), "на краю колесо отдаётся дальше");
    assert_eq!(p.ui.scroll(s), Some((0.0, 150.0)));
    p.ui.set_scroll(s, 0.0, 0.0);
    p.ui.update(0.0);
    p.ui.set_focus(Some(p.id("z")));
    p.ui.update(0.0);
    assert_eq!(p.ui.scroll(s), Some((0.0, 150.0)), "фокус показывает элемент");
    p.ui.set_scroll(s, 0.0, 0.0);
    p.ui.update(0.0);
    // Палец: до порога это щелчок, дальше прокрутка с инерцией.
    p.ui.set_pointer(1, true);
    p.press(20.0, 40.0);
    for y in [36.0, 28.0, 18.0, 8.0] {
        p.ui.pointer_move(20.0, y);
        p.ui.update(0.016);
    }
    let held = p.ui.scroll(s).unwrap().1;
    assert!((held - 32.0).abs() <= 10.5, "{held}");
    p.ui.pointer_button(Button::Primary, false);
    assert!(p.actions().is_empty(), "после прокрутки щелчка нет");
    for _ in 0..30 {
        p.ui.update(0.016);
    }
    assert!(p.ui.scroll(s).unwrap().1 > held + 10.0, "инерция");
    p.ui.set_scroll(s, 0.0, 0.0);
    p.ui.update(3.0);
    p.ui.update(0.0);
    let (x, y) = (20.0, 20.0);
    p.ui.set_scroll(s, 0.0, 0.0);
    p.ui.update(0.0);
    p.ui.tap(x, y);
    assert_eq!(p.actions(), ["hit()"]);
}

/// Лента и палец на ней: взмах, время кадра, полёт до остановки.
#[test]
fn flings_carry_the_page() {
    let list = |ratio: f32| {
        let rows = "<div class=r><b>Строка</b></div>".repeat(400);
        let mut p = page("#s { height: 300px; overflow: auto } .r { height: 33.3px; margin: 2.2px; background-color: #123 }", &format!("<div id=s>{rows}</div>"));
        p.ui.set_viewport(400.0, 300.0, ratio);
        p.ui.update(0.0);
        p.ui.set_pointer(1, true);
        p
    };
    // Взмах: палец идёт со скоростью `v`, событие раз в 8 мс, кадр раз в `frame` событий.
    let flick = |p: &mut Page, at: &mut f64, v: f32, frame: usize| {
        p.ui.set_time(*at);
        p.ui.pointer_move(20.0, 280.0);
        p.ui.pointer_button(Button::Primary, true);
        for i in 1..=10 {
            *at += 0.008;
            p.ui.set_time(*at);
            p.ui.pointer_move(20.0, 280.0 - v * 0.008 * i as f32);
            if i % frame == 0 {
                p.ui.update(0.008 * frame as f32);
            }
        }
        *at += 0.004;
        p.ui.set_time(*at);
        p.ui.pointer_button(Button::Primary, false);
    };
    let fly = |p: &mut Page, dt: f32| {
        let from = p.ui.scroll(p.id("s")).unwrap().1;
        let mut n = 0;
        while p.ui.moving_by_hand() {
            p.ui.update(dt);
            n += 1;
            assert!(n < 2000);
        }
        (p.ui.scroll(p.id("s")).unwrap().1 - from, n as f32 * dt)
    };
    // Путь зависит от взмаха, а не от того, как часто рисуются кадры.
    let mut far = vec![];
    for (frame, dt) in [(1, 0.008), (2, 0.016), (7, 0.05)] {
        let mut p = list(2.8125);
        flick(&mut p, &mut 1.0, 2000.0, frame);
        let (path, time) = fly(&mut p, dt);
        assert!((750.0..900.0).contains(&path) && (0.8..1.1).contains(&time), "{path} за {time}");
        far.push(path);
    }
    assert!(far.iter().all(|f| (f - far[0]).abs() < 5.0), "{far:?}");
    // Второй взмах вдогонку летит дальше первого.
    let (mut p, mut at) = (list(2.8125), 1.0);
    flick(&mut p, &mut at, 2000.0, 2);
    (0..6).for_each(|_| drop(p.ui.update(0.016)));
    at += 0.1;
    flick(&mut p, &mut at, 2000.0, 2);
    let more = fly(&mut p, 0.016).0;
    assert!(more > far[0] * 1.8, "{more}");
    // Палец остановился и отпущен: страница стоит.
    let mut p = list(2.8125);
    p.ui.set_time(1.0);
    p.ui.pointer_move(20.0, 280.0);
    p.ui.pointer_button(Button::Primary, true);
    p.ui.pointer_move(20.0, 100.0);
    p.ui.set_time(1.2);
    p.ui.pointer_button(Button::Primary, false);
    assert!(!p.ui.moving_by_hand());
    // Соседние строки не дрожат: при любой прокрутке промежутки на экране те же.
    let s = p.id("s");
    let rows = p.ui.query_all(p.doc, ".r").unwrap();
    let mut gaps = std::collections::HashSet::new();
    for i in 0..200 {
        p.ui.set_scroll(s, 0.0, 100.0 + i as f32 * 0.37);
        p.ui.update(0.0);
        let y = |i: usize| (p.ui.bounds(rows[i]).unwrap().y * 2.8125).round() as i32;
        gaps.insert((y(5) - y(4), y(6) - y(5), y(7) - y(6)));
    }
    assert_eq!(gaps.len(), 1, "{gaps:?}");
}

#[test]
fn page_text_selection() {
    let mut p = page("#n { user-select: none }", "<p id=a style=\"margin:0\">hello world</p><p id=n style=\"margin:0\">no</p>");
    p.ui.pointer_move(0.0, 10.0);
    p.ui.pointer_button(Button::Primary, true);
    p.ui.pointer_move(399.0, 10.0);
    p.ui.update(0.0);
    p.ui.pointer_button(Button::Primary, false);
    assert_eq!(p.ui.selected_text(), "hello world");
    p.ui.pointer_move(10.0, 10.0);
    assert_eq!(p.ui.cursor(), Cursor::Auto, "вид курсора задаёт только стиль");
    p.ui.pointer_clicks(Button::Primary, true, 2);
    p.ui.pointer_button(Button::Primary, false);
    assert_eq!(p.ui.selected_text(), "hello", "двойной щелчок берёт слово");
    p.ui.clear_selection();
    assert_eq!(p.ui.selected_text(), "");
}

#[test]
fn back_accept_and_sounds() {
    let mut p = page(
        "button { -rk-sound-click: \"ok\"; -rk-sound-focus: \"move\"; -rk-sound-hover: \"over\" }",
        "<div data-on-back=\"close()\"><button id=a data-on-click=\"a()\">A</button><button id=b>B</button></div>",
    );
    p.ui.set_focus(Some(p.id("a")));
    p.ui.take_sounds();
    p.ui.accept(true);
    p.ui.update(0.0);
    assert!(p.ui.query(p.doc, "#a:active").is_some());
    p.ui.accept(false);
    assert_eq!(p.actions(), ["a()"]);
    assert_eq!(p.ui.take_sounds().iter().map(|s| s.to_string()).collect::<Vec<_>>(), ["ok"]);
    p.ui.navigate(Dir::Right);
    assert_eq!((p.focus(), p.ui.take_sounds().len()), ("b".into(), 1));
    assert!(p.ui.back());
    assert_eq!(p.actions(), ["close()"]);
    p.ui.set_focus(None);
    let (x, y) = p.middle("a");
    p.ui.take_sounds();
    p.ui.pointer_move(x, y);
    assert_eq!(p.ui.take_sounds().iter().map(|s| s.to_string()).collect::<Vec<_>>(), ["over"]);
}

#[test]
fn reload_keeps_state() {
    let mut p = page("#a { width: 10px }", "<div id=a></div><input id=t><input id=c type=checkbox>");
    p.ui.set_focus(Some(p.id("t")));
    p.ui.text_input("abc");
    p.click("c");
    p.ui.set_focus(Some(p.id("t")));
    p.files.lock().unwrap().insert("p.css".into(), format!("{FONT}#a {{ width: 20px }}"));
    p.ui.file_changed("p.css");
    p.ui.update(0.0);
    assert_eq!(p.css("a", "width"), "20px");
    assert_eq!((p.ui.value(p.id("t")).unwrap().to_string(), p.focus()), ("abc".into(), "t".into()));
    assert!(p.ui.query(p.doc, "#c:checked").is_some());
    // Файл с ошибкой: старый экран остаётся, а ошибка видна.
    p.files.lock().unwrap().insert("p.html".into(), "<div><p></div>".into());
    p.ui.file_changed("p.html");
    p.ui.update(0.0);
    assert!(p.ui.rect(p.id("a")).is_some());
    assert!(p.ui.take_diagnostics().iter().any(|d| d.message.contains("</p>")));
}

#[test]
fn keyframes_run_and_report() {
    let mut p = page(
        "@keyframes k { from { opacity: 0; width: 0px } to { opacity: 1; width: 100px } } #a { animation: k 1s linear 2 forwards }",
        "<div id=a></div>",
    );
    for k in [EventKind::AnimationStart, EventKind::AnimationIteration, EventKind::AnimationEnd] {
        p.ui.listen(p.id("a"), k);
    }
    p.ui.update(0.25);
    assert_eq!((p.css("a", "opacity"), p.css("a", "width")), ("0.25".into(), "25px".into()));
    assert!(p.ui.animating());
    p.ui.update(1.0);
    p.ui.update(1.0);
    assert_eq!(p.kinds(), [EventKind::AnimationStart, EventKind::AnimationIteration, EventKind::AnimationEnd]);
    assert_eq!(p.css("a", "opacity"), "1");
    p.ui.update(0.0);
    assert!(!p.ui.animating(), "после конца кадры не нужны");
}

fn boxes(items: &[Item]) -> Vec<(u32, [i32; 4])> {
    items
        .iter()
        .filter_map(|i| match &i.draw {
            Draw::Box { rect, color, .. } if color.a > 0.0 => Some((color.to_u32() >> 8, [rect.x, rect.y, rect.w, rect.h].map(|v| v as i32))),
            _ => None,
        })
        .collect()
}

#[test]
fn paint_order_and_clip() {
    let mut p = page(
        "div { width: 20px; height: 20px } #a { position: relative; z-index: 2; background: #f00 } #b { background: #0f0 } #c { position: absolute; top: 0; z-index: -1; background: #00f }
         #s { overflow: hidden; width: 10px; height: 10px; border-radius: 4px } #i { background: #ff0; opacity: .5 }",
        "<div id=a></div><div id=b></div><div id=c></div><div id=s><div id=i></div></div>",
    );
    let items = p.ui.paint();
    let order: Vec<u32> = boxes(&items).iter().map(|b| b.0).collect();
    assert_eq!(order, [0x0000ff, 0x00ff00, 0xffff00, 0xff0000]);
    let inner = items.iter().find(|i| matches!(&i.draw, Draw::Box { color, .. } if color.b == 0.0 && color.g == 1.0 && color.r == 1.0)).unwrap();
    let clip = inner.clip.as_ref().expect("обрезка");
    assert_eq!((clip.rect.w, clip.radii[0]), (10.0, (4.0, 4.0)));
    assert!(matches!(&inner.draw, Draw::Box { color, .. } if (color.a - 0.5).abs() < 1e-3));
}

#[test]
fn paint_effects_and_ellipsis() {
    let mut p = page(
        "#g { width: 100px; height: 20px; background: linear-gradient(90deg, #000, #fff); box-shadow: 2px 3px 4px #f00 }
         #e { width: 60px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis } #u { text-decoration: underline }",
        "<div id=g></div><div id=e>long long long text</div><span id=u>u</span><input type=checkbox checked><input type=range><input id=t value=v>",
    );
    p.ui.set_focus(Some(p.id("t")));
    p.ui.update(0.0);
    let items = p.ui.paint();
    let Some(Draw::Fill { fill: Fill::Linear { from, to, stops }, .. }) = items.iter().map(|i| &i.draw).find(|d| matches!(d, Draw::Fill { .. })) else {
        panic!("нет градиента")
    };
    assert_eq!((from.0, to.0, stops.len()), (0.0, 100.0, 2));
    assert!(items.iter().any(|i| matches!(&i.draw, Draw::Shadow { sigma, inset: false, .. } if *sigma == 2.0)));
    assert!(items.iter().any(|i| matches!(&i.draw, Draw::Check { .. })));
    let r = p.ui.rect(p.id("e")).unwrap();
    let line = items.iter().find_map(|i| match &i.draw {
        Draw::Text { glyphs, .. } if glyphs.iter().all(|g| g.y > r.y && g.y < r.bottom()) => Some(glyphs),
        _ => None,
    });
    let line = line.expect("текст с многоточием");
    assert!(line.len() < 12 && line.iter().all(|g| g.x < 60.0), "{line:?}");
}

#[test]
fn long_press_selects_and_never_clicks() {
    let mut p = page("", "<p id=a style=\"margin:0\">hello world</p><button id=b data-on-click=\"hit()\">B</button>");
    p.ui.set_pointer(1, true);
    p.ui.pointer_move(10.0, 10.0);
    p.ui.pointer_button(Button::Primary, true);
    assert!(p.ui.long_press());
    assert_eq!(p.ui.selected_text(), "hello");
    p.ui.pointer_move(399.0, 10.0);
    p.ui.pointer_button(Button::Primary, false);
    assert_eq!(p.ui.selected_text(), "hello world", "палец ведёт край выделения");
    let r = p.ui.rect(p.id("b")).unwrap();
    p.ui.pointer_move(r.x + 5.0, r.y + 5.0);
    p.ui.pointer_button(Button::Primary, true);
    p.ui.long_press();
    p.ui.pointer_button(Button::Primary, false);
    assert!(p.actions().is_empty());
}

#[test]
fn full_turn_animation_moves() {
    let mut p = page("@keyframes spin { from { transform: rotate(0deg) } to { transform: rotate(360deg) } } #a { width: 20px; height: 20px; animation: spin 4s linear infinite }", "<div id=a></div>");
    p.ui.update(1.0);
    let a = p.id("a");
    let shown = p.ui.computed(a, "transform").unwrap();
    assert!(shown.contains("matrix(0, 1, -1, 0") || shown.contains("rotate(90deg)"), "{shown}");
    assert!(p.ui.animating());
}

#[test]
fn language_switches_text() {
    let mut p = page("", "<p id=a data-l10n=\"hi\">Hello</p><p id=b data-l10n=\"none\">Stays</p>");
    // Без перевода, как и в исходной библиотеке, виден ключ.
    assert_eq!(p.ui.text(p.id("a")).unwrap(), "hi");
    p.files.lock().unwrap().insert("ru.lang".into(), "# привет\nhi = Привет\n".into());
    assert!(p.ui.load_language("ru.lang"));
    p.ui.update(0.0);
    assert_eq!(p.ui.text(p.id("a")).unwrap(), "Привет");
    assert_eq!(p.ui.text(p.id("b")).unwrap(), "none");
    assert_eq!(p.ui.take_diagnostics().len(), 1, "о неизвестном ключе есть замечание");
    assert!(!p.ui.load_language("en.lang"));
}

#[test]
fn overlay_draws_over_the_page() {
    let mut p = page("", "<button id=a>A</button>");
    p.ui.set_focus(Some(p.id("a")));
    let (x, y) = p.middle("a");
    p.ui.pointer_move(x, y);
    p.ui.update(0.0);
    let plain = p.ui.paint().len();
    for set in [
        |o: &mut rakit::ui::Overlay| o.outlines = true,
        |o: &mut rakit::ui::Overlay| o.target = true,
        |o: &mut rakit::ui::Overlay| o.focus = true,
    ] {
        p.ui.overlay = Default::default();
        set(&mut p.ui.overlay);
        assert!(p.ui.paint().len() > plain);
    }
}

#[test]
fn held_arrow_repeats() {
    let mut p = page("button { display: block }", "<button id=a>A</button><button id=b>B</button><button id=c>C</button><button id=d>D</button>");
    p.ui.set_focus(Some(p.id("a")));
    p.ui.hold(Some(Dir::Down));
    assert_eq!(p.focus(), "b");
    p.ui.update(0.3);
    assert_eq!(p.focus(), "b");
    p.ui.update(0.11);
    assert_eq!(p.focus(), "c");
    p.ui.update(0.13);
    assert_eq!(p.focus(), "d");
    p.ui.hold(None);
    assert!(!p.ui.animating());
}

#[test]
fn password_is_never_copied() {
    let mut p = page("", "<input id=a type=password><input id=b type=text>");
    for (id, seen) in [("a", ""), ("b", "секрет")] {
        p.click(id);
        assert!(p.ui.text_input("секрет"));
        p.ui.key(Key::SelectAll);
        assert_eq!(p.ui.focused_field().unwrap().0, "секрет");
        assert_eq!(p.ui.selected_text(), seen);
        assert_eq!(p.ui.focused_password(), id == "a");
    }
}

#[test]
fn watches_files_on_disk() {
    let dir = std::env::temp_dir().join(format!("rakit-watch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("w.html");
    let write = |t: &str| std::fs::write(&file, format!("<html><head></head><body id=\"body\"><p id=\"a\">{t}</p></body></html>")).unwrap();
    write("one");
    let mut ui = new_ui(400.0, 300.0);
    ui.set_hot_reload(true);
    let d = ui.load(file.to_str().unwrap()).unwrap();
    ui.update(0.3);
    std::thread::sleep(std::time::Duration::from_millis(30));
    write("another");
    ui.update(0.3);
    ui.update(0.0);
    let text = ui.text(ui.find(d, "a").unwrap());
    std::fs::remove_file(&file).unwrap();
    std::fs::remove_dir(&dir).unwrap();
    assert_eq!(text.unwrap(), "another");
}

#[test]
fn animation_reaches_the_picture() {
    let mut p = page("@keyframes spin { from { transform: rotate(0deg) } to { transform: rotate(360deg) } } #a { width: 20px; height: 20px; background-color: #f00; animation: spin 4s linear infinite }", "<div id=a></div>");
    let mut seen = Vec::new();
    for _ in 0..4 {
        assert!(p.ui.update(0.1));
        seen.push(format!("{:?}", p.ui.paint()));
    }
    seen.dedup();
    assert_eq!(seen.len(), 4, "каждый кадр анимации рисуется по-новому");
}

#[test]
fn animation_makes_new_tiles() {
    let mut p = page("@keyframes spin { from { transform: rotate(0deg) } to { transform: rotate(360deg) } } body { overflow-y: auto } #a { width: 20px; height: 20px; border-radius: 5px; background-color: #f00; animation: spin 4s linear infinite }", "<div id=a></div>");
    let mut tiles = rakit::tiles::Tiles::<u32>::default();
    let mut n = 0;
    for i in 0..4 {
        p.ui.update(0.1);
        p.ui.compose(&mut tiles, &mut |_| { n += 1; n });
        assert_eq!(tiles.fresh, 1, "кадр {i}");
    }
}

#[test]
fn pressed_colors_reach_the_picture() {
    let mut p = page("#a { width: 90px; height: 40px; background-color: #f00; color: #00f } #a:hover { background-color: #0f0; color: #fff }", "<div id=a>text<span>more</span></div>");
    let before = format!("{:?}", p.ui.paint());
    p.ui.pointer_move(20.0, 20.0);
    assert!(p.ui.update(0.0));
    assert_eq!(p.ui.stats().layouts, 0, "цвет не требует раскладки");
    let after = format!("{:?}", p.ui.paint());
    let green = "g: 1.0, b: 0.0";
    assert!(!before.contains(green) && after.contains(green), "{after}");
    assert_eq!(after.matches("r: 1.0, g: 1.0, b: 1.0").count() > before.matches("r: 1.0, g: 1.0, b: 1.0").count(), true, "{after}");
}

#[test]
fn hidden_rows_are_not_painted() {
    let rows: String = (0..400).map(|i| format!("<div class=r>row {i}</div>")).collect();
    let mut p = page("body { margin: 0; height: 100vh; overflow-y: auto } .r { height: 30px; background-color: #f00; box-shadow: 0 0 10px #000 }", &rows);
    let screen = p.ui.viewport().height;
    let count = p.ui.paint().len();
    assert!(count < (screen / 30.0) as usize * 4 + 20, "{count}");
    // Прокрутка на место далёкой строки показывает её целиком, с тенью.
    let row = p.ui.query_all(p.doc, ".r").unwrap()[300];
    p.ui.show(row);
    p.ui.update(0.0);
    let far = p.ui.paint().len();
    assert!(far.abs_diff(count) < 12, "{count} {far}");
}

#[test]
fn large_shadow_keeps_its_tiles() {
    let rows: String = (0..200).map(|i| format!("<p>row {i}</p>")).collect();
    let mut p = page("body { margin: 0; height: 100vh; overflow-y: auto } #a { margin: 12px; border-radius: 18px; box-shadow: 0 4px 12px #000; background-color: #fff }", &format!("<div id=a>{rows}</div>"));
    let mut tiles = rakit::tiles::Tiles::<(u32, u32)>::default();
    let mut most = 0;
    let body = p.ui.query(p.doc, "body").unwrap();
    for i in 0..40 {
        p.ui.set_scroll(body, 0.0, i as f32 * 10.0);
        p.ui.update(0.0);
        let mut pixels = 0;
        p.ui.compose(&mut tiles, &mut |t| { pixels += t.width() * t.height(); (t.width(), t.height()) });
        if i > 0 {
            most = most.max(pixels);
        }
    }
    let v = p.ui.viewport();
    assert!((most as f32) < v.width * v.height * v.ratio * v.ratio * 1.2 && most < 300_000, "{most}");
}

#[test]
fn press_restyles_only_what_rules_need() {
    let rows: String = (0..200).map(|i| format!("<div class=r id=r{i}><b id=b{i}>row</b></div>")).collect();
    let mut p = page(".r:hover { background-color: #f00 }", &format!("<div id=list>{rows}</div>"));
    p.tap_down("r3");
    p.ui.update(0.0);
    assert!(p.ui.stats().styled < 12, "{}", p.ui.stats().styled);
    assert_eq!(p.css("r3", "background-color"), "rgb(255, 0, 0)");
    // Наследуемое от нажатого доходит до детей и без правила про них.
    let mut p = page(".r:hover { color: #f00 }", &format!("<div id=list>{rows}</div>"));
    p.tap_down("r3");
    p.ui.update(0.0);
    assert_eq!(p.css("b3", "color"), "rgb(255, 0, 0)");
    // Правило про потомка и про соседа.
    let mut p = page("#list:hover .r b { color: #f00 } .r:hover + .r { color: #0f0 }", &format!("<div id=list>{rows}</div>"));
    p.tap_down("r3");
    p.ui.update(0.0);
    assert_eq!(p.css("b9", "color"), "rgb(255, 0, 0)");
    assert_eq!(p.css("r4", "color"), "rgb(0, 255, 0)");
    let mut p = page(".r:hover + .r b { color: #0f0 }", &format!("<div id=list>{rows}</div>"));
    p.tap_down("r3");
    p.ui.update(0.0);
    assert_eq!(p.css("b4", "color"), "rgb(0, 255, 0)");
}

/// Стили одинаковых элементов считаются один раз, но меняются порознь.
#[test]
fn equal_elements_change_apart() {
    let mut p = page(
        "body { margin: 0 } .a { height: 40px; background-color: #f00 } .a b { color: #f00 } .a:hover { background-color: #0f0 } .a:hover b { color: #0f0 }",
        "<div class=a><b>one</b></div><div class=a><b>two</b></div><div class=a><b>three</b></div><div class=a style='background-color: #00f'><b>four</b></div>",
    );
    let count = |p: &mut Page, c: &str| format!("{:?}", p.ui.paint()).matches(c).count();
    let (red, green, blue) = ("color: Rgba { r: 1.0, g: 0.0, b: 0.0", "color: Rgba { r: 0.0, g: 1.0, b: 0.0", "color: Rgba { r: 0.0, g: 0.0, b: 1.0");
    assert_eq!((count(&mut p, red), count(&mut p, green), count(&mut p, blue)), (7, 0, 1));
    for y in [20.0, 60.0, 20.0] {
        p.ui.pointer_move(20.0, y);
        p.ui.update(0.0);
        assert_eq!(p.ui.stats().layouts, 0);
        assert_eq!((count(&mut p, red), count(&mut p, green), count(&mut p, blue)), (5, 2, 1), "{y}");
    }
    p.ui.pointer_leave();
    p.ui.update(0.0);
    assert_eq!((count(&mut p, red), count(&mut p, green)), (7, 0));
}

#[test]
fn endless_animations_are_told_apart() {
    let css = "#a { height: 20px; animation: x 1s linear infinite, y 0.005s } @keyframes y { to { color: red } } #b { height: 20px; transition: opacity 0.2s } #b:hover { opacity: 0.5 } @keyframes x { to { opacity: 0 } }";
    let mut p = page(css, "<div id=a></div><div id=b></div>");
    p.ui.update(0.01);
    assert!(p.ui.animating() && p.ui.only_endless());
    // Переход рядом с ней идёт в полном темпе и кончается сам.
    let r = p.ui.rect(p.ui.query(p.doc, "#b").unwrap()).unwrap();
    p.ui.pointer_move(r.x + 5.0, r.y + 5.0);
    p.ui.update(0.01);
    p.ui.update(0.01);
    assert!(!p.ui.only_endless());
    p.ui.update(0.3);
    p.ui.update(0.01);
    assert!(p.ui.animating() && p.ui.only_endless());
}

#[test]
fn unfinished_css_does_not_break_the_page() {
    for css in ["@keyframes a{from{", "@keyframes a{from{color:red", "@keyframes a{", "@keyframes a{from{color:red}", "@keyframes a", "a::", "b{background:,"] {
        let mut out = vec![];
        rakit::css::parse_sheet(css, "", &mut rakit::diag::Log { file: "a.css".into(), out: &mut out });
    }
}

#[test]
fn percents_in_min_max_and_clamp() {
    let mut p = page(
        "#a { width: min(100%, 300px) } #b { width: min(50%, 300px) } #c { width: clamp(100px, 10% + 10px, 200px) }
         #d { width: calc(max(25%, 50px) + 1em) } #e { padding-left: max(10%, 5px); width: 0 } #g { display: grid; grid-template-columns: min(50%, 90px) 1fr }",
        "<div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=e></div><div id=g><i id=h></i><i id=k></i></div>",
    );
    let wide = |p: &Page| ["a", "b", "c", "d", "e", "h"].map(|i| p.ui.bounds(p.id(i)).unwrap().w);
    assert_eq!(wide(&p), [300.0, 200.0, 100.0, 116.0, 40.0, 90.0]);
    p.ui.set_viewport(200.0, 300.0, 1.0);
    p.ui.update(0.0);
    assert_eq!(wide(&p), [200.0, 100.0, 100.0, 66.0, 20.0, 90.0], "итог идёт за шириной экрана");
    let mut p = page("#a { width: min(50%, 300px); height: 10px; transition: width 1s linear } #a.on { width: 0 }", "<div id=a data-class-on=\"n > 1\"></div>");
    p.ui.set("m", "n", 2.0);
    p.ui.update(0.0);
    p.ui.update(0.5);
    assert_eq!(p.ui.bounds(p.id("a")).unwrap().w, 100.0, "переход считает и такие длины");
}

#[test]
fn calc_in_angles_times_and_colors() {
    let mut p = page(
        "#a { transform: rotate(calc(45deg * 2)); transition: opacity calc(0.1s * 2 + 100ms); color: rgb(calc(100 + 50) 0 0 / calc(25% * 2)) }
         #b { background-image: linear-gradient(red, 30%, blue) } #d { grid-gap: 7px }
         #e, #a::marker { width: 33px } #a::selection { color: red }",
        "<div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=e></div>",
    );
    p.files.lock().unwrap().get_mut("p.css").unwrap().push_str("#c { background: linear-gradient(red, blue) no-repeat, linear-gradient(lime, blue) red }");
    p.ui.file_changed("p.css");
    p.ui.update(0.0);
    let said = p.ui.take_diagnostics();
    assert!(said.len() == 1 && said[0].to_string().contains("one layer"), "{said:?}");
    assert_eq!((p.css("c", "background-color"), p.css("c", "background-image")), ("rgb(255, 0, 0)".into(), "linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255))".into()));
    assert_eq!(p.css("a", "transform"), "rotate(90deg)");
    assert_eq!(p.css("a", "transition-duration"), "0.3s");
    assert_eq!(p.css("a", "color"), "rgba(150, 0, 0, 0.5)");
    assert_eq!(p.css("b", "background-image"), "linear-gradient(rgb(255, 0, 0), 30%, rgb(0, 0, 255))");
    assert_eq!(p.css("d", "row-gap"), "7px");
    assert_eq!(p.css("e", "width"), "33px");
}

#[test]
fn gradient_hint_moves_the_middle() {
    let mut p = page("#a { width: 100px; height: 100px; background-image: linear-gradient(#000, 25%, #fff) }", "<div id=a></div>");
    let stops = p.ui.paint().iter().find_map(|i| match &i.draw {
        Draw::Fill { fill: Fill::Linear { stops, .. }, .. } => Some(stops.clone()),
        _ => None,
    });
    let stops: Vec<(f32, f32)> = stops.unwrap().iter().map(|s| (s.0, s.1.r)).collect();
    assert_eq!(stops, [(0.0, 0.0), (0.25, 0.5), (1.0, 1.0)]);
}

#[test]
fn endless_animation_without_duration_is_over() {
    let mut p = page("@keyframes s { to { opacity: 0 } } #a { animation: s infinite }", "<div id=a>a</div>");
    p.ui.update(0.1);
    p.ui.update(0.1);
    assert!(!p.ui.animating());
}

#[test]
fn broken_condition_hides() {
    let mut p = page("", "<p id=ok data-if=\"!n || n\">a</p>");
    let html = p.files.lock().unwrap()["p.html"].replace("!n || n", "!missing");
    p.files.lock().unwrap().insert("p.html".into(), html);
    p.ui.file_changed("p.html");
    p.ui.update(0.0);
    assert!(p.ui.find(p.doc, "ok").and_then(|e| p.ui.rect(e)).is_none());
}

#[test]
fn number_field_can_be_cleared() {
    let mut p = page("", "<input id=t data-value=\"n\"><input id=u>");
    p.click("t");
    p.ui.key(Key::SelectAll);
    p.ui.key(Key::Delete);
    let text = |p: &mut Page| {
        p.ui.key(Key::SelectAll);
        p.ui.selected_text()
    };
    p.ui.update(0.0);
    assert_eq!((text(&mut p), p.ui.get("m", "n").unwrap()), ("".into(), 1.0.into()), "поле пустое, в модели прежнее число");
    p.ui.text_input("-");
    p.ui.text_input("7");
    p.ui.update(0.0);
    assert_eq!((text(&mut p), p.ui.get("m", "n").unwrap()), ("-7".into(), (-7.0).into()));
    p.ui.key(Key::Delete);
    p.click("u");
    p.click("t");
    assert_eq!(text(&mut p), "-7", "без числа поле возвращает значение модели");
    // Число со степенью набирается по знаку и стирается с конца.
    p.ui.key(Key::SelectAll);
    for c in ["1", "e", "5"] {
        p.ui.text_input(c);
    }
    assert_eq!((text(&mut p), p.ui.get("m", "n").unwrap()), ("1e5".into(), 100000.0.into()));
    p.ui.key(Key::End);
    p.ui.key(Key::Backspace);
    assert_eq!(text(&mut p), "1e");
    p.ui.text_input("-7");
    // Замена на тот же текст снимает выделение.
    p.ui.key(Key::SelectAll);
    p.ui.text_input("-7");
    assert_eq!(p.ui.selected_text(), "");
}

#[test]
fn typed_text_outlives_the_type() {
    let mut p = page("", "<input id=t type=password>");
    p.ui.update(0.0);
    p.click("t");
    p.ui.text_input("тайна");
    assert!(p.ui.focused_password());
    let t = p.id("t");
    p.ui.set_attribute(t, "type", Some("text"));
    p.ui.update(0.0);
    assert!(!p.ui.focused_password());
    p.ui.key(Key::SelectAll);
    assert_eq!(p.ui.selected_text(), "тайна");
}

/// Палец меняет ползунок только касанием на месте или движением вбок.
#[test]
fn finger_scrolls_over_a_slider() {
    let mut p = page(
        "#s { height: 100px; overflow: auto } #r { display: block; width: 200px; height: 40px; margin: 0 } #z { height: 500px }",
        "<div id=s><input type=range id=r data-value=\"n\" min=0 max=100><div id=z></div></div>",
    );
    p.ui.set("m", "n", 50.0);
    p.ui.update(0.0);
    let n = |p: &Page| p.ui.get("m", "n").unwrap().as_f64().unwrap();
    p.ui.set_pointer(1, true);
    p.press(180.0, 30.0);
    assert_eq!(n(&p), 50.0, "касание само ничего не меняет");
    for y in [20.0, 10.0, 0.0] {
        p.ui.pointer_move(180.0, y);
        p.ui.update(0.016);
    }
    p.ui.pointer_button(Button::Primary, false);
    assert_eq!(n(&p), 50.0, "вертикальная протяжка прокручивает");
    let s = p.id("s");
    assert!(p.ui.scroll(s).unwrap().1 > 10.0);
    // Касание летящей страницы только останавливает её.
    assert!(p.ui.moving_by_hand());
    p.press(180.0, 5.0);
    p.ui.pointer_button(Button::Primary, false);
    assert_eq!(n(&p), 50.0);
    p.ui.set_scroll(s, 0.0, 0.0);
    p.ui.update(0.0);
    p.press(100.0, 20.0);
    p.ui.pointer_move(150.0, 22.0);
    p.ui.pointer_move(192.0, 22.0);
    assert_eq!(n(&p), 100.0, "вбок ползунок идёт за пальцем");
    p.ui.pointer_button(Button::Primary, false);
    p.press(8.0, 20.0);
    p.ui.pointer_button(Button::Primary, false);
    assert_eq!(n(&p), 0.0, "касание на месте ставит ползунок");
}

#[test]
fn caret_lands_near_the_finger_in_a_long_field() {
    let mut p = page("#t { width: 380px; letter-spacing: 1px }", "<input id=t>");
    p.click("t");
    let long = "мир и word fi ".repeat(1500);
    p.ui.text_input(&long);
    p.ui.key(Key::Home);
    p.ui.update(0.0);
    let start = std::time::Instant::now();
    let r = p.ui.bounds(p.id("t")).unwrap();
    p.press(r.x + 4.0, r.y + 5.0);
    p.ui.pointer_move(r.x + 200.0, r.y + 5.0);
    p.ui.pointer_button(Button::Primary, false);
    assert!(start.elapsed().as_millis() < 1500, "{:?}", start.elapsed());
    let got = p.ui.selected_text();
    assert!(long.starts_with(&got) && (12..60).contains(&got.chars().count()), "{got}");
}

#[test]
fn reload_keeps_the_scroll_without_an_id() {
    let mut p = page("section { height: 100px; overflow: auto } section div { height: 900px }", "<section></section><section><div></div></section>");
    let s = p.ui.query_all(p.doc, "section").unwrap()[1];
    p.ui.set_scroll(s, 0.0, 70.0);
    p.ui.update(0.0);
    p.files.lock().unwrap().get_mut("p.html").unwrap().push_str("<!-- -->");
    p.ui.file_changed("p.html");
    p.ui.update(0.0);
    let s = p.ui.query_all(p.doc, "section").unwrap()[1];
    assert_eq!(p.ui.scroll(s), Some((0.0, 70.0)));
}

#[test]
fn huge_blur_and_tiny_repeats_are_cheap() {
    let mut p = page(
        "#a { text-shadow: 0 0 9999px red; transform: rotate(3deg); box-shadow: inset 0 0 9999px red } #b { width: 390px; height: 4000px; background-image: linear-gradient(red, blue); background-size: 1px 1px }",
        "<div id=a>text</div><div id=b></div>",
    );
    let start = std::time::Instant::now();
    assert!(p.ui.snapshot(&mut Default::default()).is_some());
    let mut tiles = rakit::tiles::Tiles::default();
    p.ui.compose(&mut tiles, &mut |p| p);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    assert!(!tiles.is_empty());
    p.ui.set_viewport(400.0, 20.0, 1.0);
    p.ui.update(0.0);
    p.ui.compose(&mut tiles, &mut |p| p);
    let all = tiles.len();
    tiles.trim();
    assert!(tiles.len() < all && tiles.take_gone().len() == all - tiles.len(), "лишние плитки отданы");
}

/// Палец, ушедший с поля или ползунка, их не трогает.
#[test]
fn finger_that_left_does_nothing() {
    let mut p = page(
        "#t, #r { display: block; width: 200px; height: 30px; margin: 0; padding: 0 } #z { height: 100px }",
        "<input id=t value=\"some long text\"><input type=range id=r data-value=\"n\" min=0 max=100><div id=z></div><button id=b data-on-click=\"run(missing)\">b</button>",
    );
    p.ui.set_pointer(1, true);
    p.press(100.0, 45.0);
    p.ui.pointer_move(102.0, 100.0);
    p.ui.pointer_button(Button::Primary, false);
    assert_eq!(p.ui.get("m", "n").unwrap(), 1.0.into());
    p.press(20.0, 10.0);
    p.ui.pointer_move(22.0, 100.0);
    p.ui.pointer_button(Button::Primary, false);
    assert!(p.ui.focused_field().is_none(), "фокус не ставится");
    p.click("t");
    p.press(20.0, 10.0);
    p.ui.pointer_move(90.0, 10.0);
    p.ui.pointer_button(Button::Primary, false);
    assert!(p.ui.focused_field().is_some() && p.ui.selected_text().is_empty(), "движение пальца по полю не выделяет");
    p.click("b");
    assert!(p.actions().is_empty(), "с неизвестным значением функция не вызывается");
}

#[test]
fn a_checkbox_keeps_the_number() {
    let mut p = page("", "<input type=checkbox id=c data-value=\"n\">");
    p.click("c");
    assert_eq!(p.ui.get("m", "n").unwrap(), 0.0.into());
    p.click("c");
    assert_eq!(p.ui.get("m", "n").unwrap(), 1.0.into());
}

#[test]
fn line_height_and_layers_follow_css() {
    let p = page(
        "#a { line-height: min(100%, 40px) } #b { background-color: blue } @supports (grid-gap: 1px) { #b { width: 50px } }",
        "<div id=a>a</div><div id=b>b</div>",
    );
    assert_eq!((p.ui.bounds(p.id("a")).unwrap().h, p.ui.bounds(p.id("b")).unwrap().w), (16.0, 50.0));
    assert!(rakit::style::parse_value("background-color", &[], "").is_none());
}

/// Длинный текст рисует только видимые строки, а картинка от этого не меняется.
#[test]
fn long_text_paints_what_is_seen() {
    let text: String = (0..3000).map(|i| format!("line {i}\n")).collect();
    let mut p = page("body { height: 300px; overflow: auto } pre { margin: 0; text-shadow: 3px 4px 2px red }", &format!("<pre id=t>{text}</pre>"));
    let body = p.id("body");
    p.ui.set_scroll(body, 0.0, 31000.0);
    p.ui.update(0.0);
    let items = p.ui.paint().iter().filter(|i| matches!(i.draw, Draw::Text { .. })).count();
    assert!((30..80).contains(&items), "{items}");
    // Сдвинутый издалека элемент виден, хотя его строка за экраном.
    let far = "x<br>".repeat(100);
    let mut p = page("body { height: 300px } #t { height: 100px } #s { position: relative; top: -1900px }", &format!("<div id=t>{far}<span id=s>here</span></div>"));
    let at = p.ui.bounds(p.id("s")).unwrap();
    assert!(at.y > 0.0 && at.y < 300.0, "{at:?}");
    let seen = |i: &rakit::paint::Item| matches!(&i.draw, Draw::Text { glyphs, .. } if glyphs.len() == 4);
    assert!(p.ui.paint().iter().any(seen));
}

/// Самая глубокая страница помещается в половину стека потока рисования.
#[test]
fn deep_nesting_fits_the_stack() {
    let run = || {
        for kind in ["block", "flex", "grid", "inline-block", "inline"] {
            let mut p = page(&format!("div {{ display: {kind}; padding: 1px }}"), "<p id=a>a</p>");
            let deep = |n: usize| format!("<html><head><link rel=stylesheet href=p.css></head><body>{}<button>x</button>{}</body></html>", "<div>".repeat(n), "</div>".repeat(n));
            p.files.lock().unwrap().insert("ok.html".into(), deep(60));
            p.files.lock().unwrap().insert("deep.html".into(), deep(9000));
            assert!(p.ui.load("ok.html").is_some());
            p.ui.update(0.0);
            p.ui.paint();
            p.ui.pointer_move(5.0, 5.0);
            assert!(p.ui.load("deep.html").is_none());
            assert!(p.ui.take_diagnostics().iter().any(|d| d.to_string().contains("nest deeper")));
            // Шаблон зовёт сам себя со дна.
            let own = format!("<html><body><template id=x-a>{}<x-a></x-a>{}</template><x-a></x-a></body></html>", "<div>".repeat(60), "</div>".repeat(60));
            p.files.lock().unwrap().insert("own.html".into(), own);
            assert!(p.ui.load("own.html").is_some());
            p.ui.update(0.0);
            p.ui.paint();
        }
    };
    std::thread::Builder::new().stack_size(1 << 20).spawn(run).unwrap().join().unwrap();
}

/// Стрелки есть не в каждом шрифте, а в наборе знаков может не быть пробела:
/// вместо него рисовался пустой квадратик.
#[test]
fn space_after_a_symbol_is_not_a_box() {
    let mut ui = Ui::new(Box::new(rakit::fonts::FileFonts::new().with_system()));
    ui.set_loader(Box::new(|_| Ok("<!DOCTYPE html><html><head></head><body><p id=\"t\">\u{2193} 1 \u{2191} 2</p></body></html>".into())));
    ui.set_default_font("sans-serif");
    ui.set_viewport(300.0, 100.0, 1.0);
    ui.load("/a.html").unwrap();
    ui.update(0.0);
    let mut boxes = 0;
    let mut glyphs = 0;
    for item in ui.paint() {
        if let Draw::Text { glyphs: g, .. } = &item.draw {
            glyphs += g.len();
            boxes += g.iter().filter(|g| g.id == 0).count();
        }
    }
    assert!(glyphs == 0 || boxes == 0, "квадратиков {boxes} из {glyphs}");
}

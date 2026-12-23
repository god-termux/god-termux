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

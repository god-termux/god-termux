#![allow(dead_code)]
use rakit::fonts::FileFonts;
use rakit::{DocId, Ui, Value};
use std::path::PathBuf;

pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}
pub fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}
pub fn new_ui(width: f32, height: f32) -> Ui {
    let mut ui = Ui::new(Box::new(FileFonts::default()));
    ui.set_viewport(width, height, 1.0);
    // Шрифты меню лежат вместе со шрифтами эталонов.
    ui.set_loader(Box::new(|p| std::fs::read(p.replace("/menu/fonts/", "/browser/fonts/"))));
    ui
}
pub fn open(ui: &mut Ui, page: &str) -> DocId {
    let path = root().join(page);
    let doc = ui.load(path.to_str().unwrap()).unwrap_or_else(|| panic!("{page}: {:?}", ui.take_diagnostics()));
    doc
}
/// Эталон `NAME`: страница, данные и изменения; возвращает номер документа.
pub fn fixture(name: &str, viewport: (f32, f32)) -> (Ui, DocId) {
    let mut page = format!("browser/{name}.html");
    let mut ui = new_ui(viewport.0, viewport.1);
    if let Ok(data) = std::fs::read_to_string(root().join(format!("browser/{name}.data.txt"))) {
        let (mut model, mut texts) = (String::new(), std::collections::HashMap::new());
        for line in data.lines() {
            let mut w = line.splitn(3, ' ');
            let (kind, key, rest) = (w.next().unwrap_or(""), w.next().unwrap_or(""), w.next().unwrap_or(""));
            match kind {
                "page" => page = key.replace("samples/", ""),
                "model" => model = key.into(),
                "value" => {
                    let v = match rest {
                        "true" => Value::from(true),
                        "false" => Value::from(false),
                        r => match r.parse::<f64>() {
                            Ok(n) => Value::from(n),
                            _ => Value::from(r.trim_matches('"')),
                        },
                    };
                    ui.set(&model, key, v);
                }
                "text" => {
                    texts.insert(key.to_string(), rest.to_string());
                }
                _ => {}
            }
        }
        ui.set_localize(move |k| texts.get(k).cloned());
    }
    let doc = open(&mut ui, &page);
    (ui, doc)
}
pub fn change(ui: &mut Ui, doc: DocId, line: &str) {
    let mut w = line.splitn(3, ' ');
    let (kind, id, rest) = (w.next().unwrap(), w.next().unwrap_or(""), w.next().unwrap_or(""));
    let e = ui.find(doc, id).unwrap_or_else(|| panic!("нет элемента {id}"));
    let ok = match kind {
        "add-class" => ui.add_class(e, rest),
        "remove-class" => ui.remove_class(e, rest),
        "set-text" => ui.set_text(e, rest),
        "set-attribute" => {
            let (n, v) = rest.split_once(' ').unwrap_or((rest, ""));
            ui.set_attribute(e, n, Some(v))
        }
        "remove-attribute" => ui.set_attribute(e, rest, None),
        "scroll" | "set-scroll" => {
            let (x, y) = rest.split_once(' ').unwrap();
            ui.set_scroll(e, x.parse().unwrap(), y.parse().unwrap())
        }
        k => panic!("неизвестное изменение {k}"),
    };
    assert!(ok, "{line}");
}

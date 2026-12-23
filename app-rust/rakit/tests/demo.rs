//! Встроенный пример God Terminal: без замечаний, рисуется и отвечает на касания.
use rakit::{expr::Value, fonts::FileFonts, input::Button, raster::Raster, ui::Ui};
use std::sync::Arc;

#[test]
fn demo_page_works() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/rakit_demo");
    if !std::path::Path::new("/system/fonts/Roboto-Regular.ttf").exists() {
        return;
    }
    let t = std::time::Instant::now();
    let lap = |what: &str| println!("{what}: {} мс", t.elapsed().as_millis());
    let mut ui = Ui::new(Box::new(FileFonts::new().with_system()));
    ui.set_default_font("sans-serif");
    ui.set_viewport(393.0, 780.0, 2.75);
    ui.set("app", "level", 40.0);
    ui.set("app", "motion", true);
    ui.set("app", "command", "uname -a");
    ui.set("app", "path", "~/.config/god-termux/rakit");
    ui.set("app", "sessions", 2.0);
    ui.set("app", "dark", std::env::var("LIGHT").is_err());
    ui.set("app", "list", Value::List(Arc::new(["pkg", "arch", "adb", "wayland", "gpu", "макросы"].map(Value::from).into())));
    let d = ui.load(&format!("{dir}/index.html")).expect("страница читается");
    lap("разбор");
    ui.update(0.0);
    lap("первая раскладка");
    ui.update(0.3);
    lap("анимация");
    let mut tiles = rakit::tiles::Tiles::default();
    let ops = ui.compose(&mut tiles, &mut Arc::new).len();
    println!("шагов {ops}, плиток {}", tiles.fresh);
    lap("первый кадр");
    for _ in 0..10 {
        ui.update(0.016);
        ui.compose(&mut tiles, &mut Arc::new);
    }
    lap("ещё 10 кадров");
    let log: Vec<String> = ui.take_diagnostics().iter().map(|d| d.to_string()).collect();
    if let Ok(dir) = std::env::var("SAVE") {
        ui.snapshot(&mut Raster::default()).unwrap().save_png(format!("{dir}/demo.png")).unwrap();
    }
    assert!(log.is_empty(), "{log:#?}");
    let button = ui.query(d, ".grid button").unwrap();
    let r = ui.rect(button).unwrap();
    ui.set_pointer(1, true);
    ui.pointer_move(r.x + 20.0, r.y + 20.0);
    ui.pointer_button(Button::Primary, true);
    ui.pointer_button(Button::Primary, false);
    let a = ui.take_actions();
    assert_eq!((&*a[0].name, a[0].args[0].to_string()), ("run", "uname -a".to_string()));
    // Палец ведёт страницу вверх.
    let body = ui.query(d, "body").unwrap();
    ui.pointer_move(200.0, 700.0);
    ui.pointer_button(Button::Primary, true);
    for i in 1..10 {
        ui.pointer_move(200.0, 700.0 - 30.0 * i as f32);
        ui.update(0.016);
    }
    ui.pointer_button(Button::Primary, false);
    assert!(ui.scroll(body).unwrap().1 > 50.0, "{:?} из {:?}", ui.scroll(body), ui.scroll_size(body));
}

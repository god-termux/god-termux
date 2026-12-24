//! Сколько стоит кадр ядра. Запуск: `cargo test --release --features raster --test speed -- --ignored --nocapture`.
#![cfg(feature = "raster")]
use rakit::{fonts::FileFonts, input::Button, tiles::Tiles, ui::Ui};
use std::time::Instant;

fn long() -> Ui {
    rows(300)
}
fn rows(n: usize) -> Ui {
    let rows: String = (0..n)
        .map(|i| format!("<div class='r'><i></i><b>Строка {i}</b><span>подпись номер {}</span><button>Да</button></div>", i * 7))
        .collect();
    let html = format!("<!DOCTYPE html><html><head><link rel='stylesheet' href='s.css'></head><body><div class='all'>{rows}</div></body></html>");
    let css = "body{margin:0;height:100vh;overflow-y:auto;font-family:sans-serif;font-size:16px;background-color:#101216;color:#eee}
        .all{margin:12px;border-radius:18px;background-color:#1a1d23;border:1px solid #333;box-shadow:0 4px 12px #0008}
        .r{display:flex;align-items:center;gap:10px;margin:10px;padding:12px;border-radius:14px;background-color:#23262d;box-shadow:0 2px 6px #0006}
        i{width:36px;height:36px;border-radius:10px;background-image:linear-gradient(135deg,#2f6bff,#ff5c8a)} span{flex-grow:1;color:#9aa}
        button{padding:8px 14px;border:none;border-radius:10px;background-color:#7aa7ff}";
    let mut ui = Ui::new(Box::new(FileFonts::new().with_system()));
    ui.set_loader(Box::new(move |p| Ok(if p.ends_with(".html") { html.clone() } else { css.into() }.into())));
    ui.set_viewport(540.0, 1140.0, 2.0);
    ui.load("p.html").unwrap();
    ui
}

/// Время процессора этого потока, мс: без пауз, когда ядро спит или занято.
fn cpu() -> f64 {
    let s = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    s.split(' ').next().unwrap().parse::<f64>().unwrap() / 1e6
}

#[test]
#[ignore]
fn long_page_parts() {
    let mut ui = long();
    ui.update(0.0);
    let d = ui.documents()[0];
    let mut tiles = Tiles::<u32>::default();
    ui.compose(&mut tiles, &mut |_| 0);
    let body = ui.query(d, "body").unwrap();
    let n = 100;
    let lap = |f: &mut dyn FnMut()| {
        let (t, c) = (Instant::now(), cpu());
        (0..n).for_each(|_| f());
        (t.elapsed().as_secs_f64() * 1e3 / n as f64, (cpu() - c) / n as f64)
    };
    let l = &ui.doc(d).unwrap().layout;
    println!("коробок {}", l.boxes.len());
    println!("сцена {:.2?}", lap(&mut || drop(rakit::paint::Scene::new(l, 2.0, Some(rakit::layout::R { x: 0.0, y: 0.0, w: 540.0, h: 1140.0 })))));
    println!("сцена и список {:.2?}", lap(&mut || drop(ui.paint())));
    println!("то же и готовые плитки {:.2?}", lap(&mut || drop(ui.compose(&mut tiles, &mut |_| 0))));
    println!("предметов {}, плиток {}", ui.paint().len(), tiles.len());
    // Рывки: самые долгие кадры прокрутки.
    let mut all = Vec::new();
    for i in 0..240 {
        let (t, c) = (Instant::now(), cpu());
        ui.set_scroll(body, 0.0, i as f32 * 25.0);
        ui.update(0.008);
        let u = t.elapsed().as_secs_f64() * 1e3;
        ui.compose(&mut tiles, &mut |_| 0);
        all.push((t.elapsed().as_secs_f64() * 1e3, cpu() - c, u, tiles.fresh, i));
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!("долгие кадры (всего, процессор, обновление, плиток, номер): {:.1?}", &all[..6]);
    println!("средний {:.2?}", all[120]);
}

#[test]
#[ignore]
fn long_page_scroll() {
    let t = Instant::now();
    let mut ui = long();
    ui.update(0.0);
    println!("разбор и раскладка {:.1} мс", t.elapsed().as_secs_f64() * 1e3);
    let mut tiles = Tiles::<u32>::default();
    let t = Instant::now();
    ui.compose(&mut tiles, &mut |_| 0);
    println!("первая картинка {:.1} мс, плиток {}", t.elapsed().as_secs_f64() * 1e3, tiles.fresh);
    ui.set_pointer(1, true);
    ui.pointer_move(270.0, 1000.0);
    ui.pointer_button(Button::Primary, true);
    let (mut parts, mut worst, mut fresh, mut pixels) = ([0f64; 4], 0f64, 0, 0u64);
    let n = 60;
    for i in 1..=n {
        let mut t = Instant::now();
        let mut lap = |p: &mut f64| {
            let d = t.elapsed().as_secs_f64() * 1e3;
            *p += d;
            t = Instant::now();
            d
        };
        ui.pointer_move(270.0, 1000.0 - 12.0 * i as f32);
        let mut all = lap(&mut parts[0]);
        ui.update(1.0 / 120.0);
        all += lap(&mut parts[1]);
        ui.paint();
        lap(&mut parts[2]);
        ui.compose(&mut tiles, &mut |p| { pixels += (p.width() * p.height()) as u64; 0 });
        all += lap(&mut parts[3]);
        worst = worst.max(all);
        fresh += tiles.fresh;
    }
    let [a, b, c, d] = parts.map(|p| p / n as f64);
    println!("палец {a:.2}, обновление {b:.2}, список {c:.2}, список и плитки {d:.2} мс; худший кадр {worst:.1} мс; плиток {fresh}, точек {} млн", pixels / 1_000_000);
}

fn memory() -> f64 {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap();
    s.split(' ').nth(1).unwrap().parse::<f64>().unwrap() * 4096.0 / 1e6
}

#[test]
#[ignore]
fn scrolling_does_not_grow() {
    let mut ui = long();
    ui.update(0.0);
    let d = ui.documents()[0];
    let body = ui.query(d, "body").unwrap();
    let mut tiles = Tiles::<std::sync::Arc<Vec<u8>>>::default();
    let mut seen = Vec::new();
    for round in 0..6 {
        for i in 0..400 {
            let y = if i < 200 { i } else { 400 - i } as f32 * 15.0;
            ui.set_scroll(body, 0.0, y);
            ui.update(0.008);
            ui.compose(&mut tiles, &mut |p| std::sync::Arc::new(p.take()));
            tiles.take_gone();
        }
        println!("круг {round}: {:.0} МБ, плиток {}", memory(), tiles.len());
        seen.push(memory());
    }
    assert!(seen[5] < seen[1] + 15.0, "{seen:?}");
}

/// Открытие встроенной страницы по частям.
#[test]
#[ignore]
fn opening_parts() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/rakit_demo");
    for round in 0..3 {
        let (mut t, mut c) = (Instant::now(), cpu());
        let mut said = String::new();
        let mut lap = |what: &str| {
            said += &format!("{what} {:.1} ({:.1}); ", t.elapsed().as_secs_f64() * 1e3, cpu() - c);
            (t, c) = (Instant::now(), cpu());
        };
        let fonts = FileFonts::new().with_system();
        lap("шрифты");
        let mut ui = Ui::new(Box::new(fonts));
        ui.set_default_font("sans-serif");
        ui.set_viewport(393.0, 780.0, 2.75);
        ui.set("app", "level", 40.0);
        ui.set("app", "motion", false);
        for name in ["command", "path"] {
            ui.set("app", name, "~/.config/god-termux");
        }
        ui.set("app", "sessions", 2.0);
        ui.set("app", "dark", true);
        ui.set("app", "list", rakit::expr::Value::List(std::sync::Arc::new(["pkg", "arch", "adb"].map(rakit::expr::Value::from).into())));
        ui.load(&format!("{dir}/index.html")).unwrap();
        lap("разбор");
        ui.update(0.0);
        lap("стили и раскладка");
        let mut tiles = Tiles::<u32>::default();
        let mut sizes = Vec::new();
        let mut last = Instant::now();
        ui.compose(&mut tiles, &mut |p| {
            sizes.push(((last.elapsed().as_secs_f64() * 1e4).round() / 10.0, p.width(), p.height()));
            last = Instant::now();
            0
        });
        lap("картинки");
        println!("{round}: {said}");
        sizes.sort_by(|a, b| b.0.total_cmp(&a.0));
        println!("   дорогие плитки (мс, размер): {:?}", &sizes[..8]);
    }
}

/// Цена точки у разных рисунков.
#[test]
#[ignore]
fn price_of_kinds() {
    let long_text = "Эта страница свёрстана на HTML и CSS. ".repeat(30);
    for (name, css, text) in [
        ("градиент", "background-image: linear-gradient(135deg, #2f6bff, #7a3cff 60%, #ff5c8a)", ""),
        ("круговой градиент", "background-image: radial-gradient(#2f6bff, #ff5c8a)", ""),
        ("градиент с углами", "border-radius: 20px; background-image: linear-gradient(135deg, #2f6bff, #7a3cff 60%, #ff5c8a)", ""),
        ("тень", "border-radius: 16px; background-color: #fff; box-shadow: 0 4px 12px #0008", ""),
        ("большая тень", "border-radius: 16px; background-color: #fff; box-shadow: 0 4px 60px #0008", ""),
        ("тень внутрь", "border-radius: 16px; box-shadow: inset 0 4px 12px #0008", ""),
        ("разная рамка", "border-radius: 16px; border: 3px solid #f00; border-top-color: #00f", ""),
        ("текст", "", long_text.as_str()),
    ] {
        let html = format!("<!DOCTYPE html><html><head><link rel='stylesheet' href='s.css'></head><body><div>{text}</div></body></html>");
        let css = format!("body {{ margin: 40px; font-family: sans-serif }} div {{ height: 400px; {css} }}");
        let mut ui = Ui::new(Box::new(FileFonts::new().with_system()));
        ui.set_loader(Box::new(move |p| Ok(if p.ends_with(".html") { html.clone() } else { css.clone() }.into())));
        ui.set_viewport(400.0, 480.0, 2.75);
        ui.load("p.html").unwrap();
        ui.update(0.0);
        let mut best = (f64::MAX, 0, 0.0);
        for _ in 0..3 {
            let (mut tiles, mut n) = (Tiles::<u32>::default(), 0);
            let t = Instant::now();
            ui.compose(&mut tiles, &mut |p| { n += p.width() * p.height(); 0 });
            let ms = t.elapsed().as_secs_f64() * 1e3;
            if ms < best.0 {
                best = (ms, tiles.fresh, n as f64 / 1e6);
            }
        }
        println!("{name}: {:.1} мс, плиток {}, {:.2} млн точек", best.0, best.1, best.2);
    }
}

/// Во сколько обходится страница в десять раз длиннее.
#[test]
#[ignore]
fn price_of_length() {
    for n in [300, 3000] {
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        let mut ui = rows(n);
        let read = ms(t);
        ui.update(0.0);
        let laid = ms(t) - read;
        let mut tiles = Tiles::<u32>::default();
        let t = Instant::now();
        ui.compose(&mut tiles, &mut |_| 0);
        let first = ms(t);
        let body = ui.query(ui.documents()[0], "body").unwrap();
        let mut parts = [0f64; 3];
        for i in 0..100 {
            let t = Instant::now();
            ui.set_scroll(body, 0.0, 400.0 + i as f32 * 12.0);
            parts[0] += ms(t) / 100.0;
            let t = Instant::now();
            ui.update(0.008);
            parts[1] += ms(t) / 100.0;
            let t = Instant::now();
            ui.compose(&mut tiles, &mut |_| 0);
            parts[2] += ms(t) / 100.0;
        }
        println!("{n} строк: чтение и стили {read:.0}, раскладка {laid:.0}, картинки {first:.0} мс; кадр: сдвиг, обновление, список {parts:.2?}");
    }
}

//! Сколько стоит кадр ядра. Запуск: `cargo test --release --features raster --test speed -- --ignored --nocapture`.
#![cfg(feature = "raster")]
use rakit::{fonts::FileFonts, input::Button, tiles::Tiles, ui::Ui};
use std::time::Instant;

fn long() -> Ui {
    let rows: String = (0..300)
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

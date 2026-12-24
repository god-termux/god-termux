//! Сверка рисования со снимками Chrome. `SAVE=папка` пишет наши снимки.
mod common;
use common::*;
use rakit::raster::Raster;

/// Снимок Chrome в серых тонах: ширина, высота, точки.
fn pgm(name: &str) -> (usize, usize, Vec<u8>) {
    let b = std::fs::read(root().join(format!("browser/{name}.chrome.pgm"))).unwrap();
    let head: Vec<usize> = b.iter().enumerate().filter(|c| c.1.is_ascii_whitespace()).map(|c| c.0).take(4).collect();
    let num = |a: usize, b2: usize| std::str::from_utf8(&b[a + 1..b2]).unwrap().parse().unwrap();
    (num(head[0], head[1]), num(head[1], head[2]), b[head[3] + 1..].to_vec())
}

/// Средняя и наибольшая разница точек и доля точек с большой разницей.
fn compare(name: &str, scale: f32) -> (f32, u8, f32) {
    let file = if scale == 1.0 { name.to_string() } else { format!("{name}@{scale}") };
    let (w, h, want) = pgm(&file);
    let (mut ui, _) = fixture(name, (800.0, 513.0));
    ui.set_viewport(800.0, 513.0, scale);
    ui.update(0.0);
    let pix = ui.snapshot(&mut Raster::default()).unwrap();
    let wide = pix.width() as usize;
    if let Ok(dir) = std::env::var("SAVE") {
        pix.save_png(format!("{dir}/{file}.png")).unwrap();
        let mut out = format!("P5 {w} {h} 255\n").into_bytes();
        out.extend((0..w * h).map(|i| pix.data()[(i / w * wide + i % w) * 4]));
        std::fs::write(format!("{dir}/{file}.pgm"), out).unwrap();
    }
    let diff: Vec<u8> = (0..w * h).map(|i| want[i].abs_diff(pix.data()[(i / w * wide + i % w) * 4])).collect();
    let sum: f32 = diff.iter().map(|d| *d as f32).sum();
    let far = diff.iter().filter(|d| **d > 64).count() as f32;
    (sum / diff.len() as f32, *diff.iter().max().unwrap(), far / diff.len() as f32 * 100.0)
}

#[test]
fn pictures_match_chrome() {
    let mut bad = false;
    for (name, scale, limit) in [
        ("round_box", 1.0, 0.3),
        ("round_clip", 1.0, 0.3),
        ("shape_controls", 1.0, 0.3),
        ("shape_controls", 2.5, 0.3),
        ("shape_details", 1.0, 0.3),
        ("shape_details", 2.5, 0.3),
        ("shape_edges", 1.0, 0.3),
        ("shape_edges", 2.5, 0.3),
        ("shape_nested", 1.0, 0.3),
        ("shape_nested", 2.5, 0.3),
        ("text_sharp", 1.0, 5.0),
    ] {
        let (mean, worst, far) = compare(name, scale);
        let miss = mean > limit;
        bad |= miss;
        println!("{} {name}@{scale}: в среднем {mean:.3}, хуже всего {worst}, далёких точек {far:.3}%", if miss { "ПЛОХО" } else { "ок   " });
    }
    assert!(!bad);
}

/// Кадр из прямоугольников и плиток против того же кадра, нарисованного сразу.
#[test]
fn tiles_match_direct_drawing() {
    use rakit::tiles::{flatten, Tiles};
    use std::sync::Arc;
    let mut bad = vec![];
    for (name, scale) in [
        ("round_box", 1.0),
        ("round_clip", 1.0),
        ("shape_controls", 2.75),
        ("shape_details", 2.75),
        ("shape_edges", 1.0),
        ("shape_nested", 2.75),
        ("text_sharp", 2.75),
    ] {
        let (mut ui, _) = fixture(name, (800.0, 513.0));
        ui.set_viewport(400.0, 300.0, scale);
        ui.update(0.0);
        let whole = ui.snapshot(&mut Raster::default()).unwrap();
        let mut tiles = Tiles::default();
        let ops = ui.compose(&mut tiles, &mut Arc::new);
        let first = tiles.fresh;
        assert_eq!(ui.compose(&mut tiles, &mut Arc::new), ops, "{name}: второй кадр такой же");
        assert_eq!(tiles.fresh, 0, "{name}: плитки берутся из запаса");
        let mut pix = rakit::raster::Pixmap::new(whole.width(), whole.height()).unwrap();
        pix.data_mut().fill(255);
        flatten(&ops, &mut pix, scale);
        let diff = || whole.data().iter().zip(pix.data()).map(|(a, b)| a.abs_diff(*b));
        let mean = diff().map(|d| d as f32).sum::<f32>() / whole.data().len() as f32;
        let far = diff().filter(|d| *d > 64).count();
        println!("{name}@{scale}: шагов {}, плиток {first}, в среднем {mean:.4}, хуже всего {}, далёких {far}", ops.len(), diff().max().unwrap());
        if mean > 0.05 && name != "text_sharp" || mean > 1.5 {
            bad.push(name);
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// Тени и градиенты по формуле против общего пути: лишний поворот на
/// ничтожный угол заставляет рисовать точка за точкой.
#[test]
fn formulas_match_the_plain_way() {
    let mut bad = vec![];
    for css in [
        "border-radius: 16px; box-shadow: 0 4px 12px #000",
        "border-radius: 40px 8px 0 24px; box-shadow: 6px 10px 30px 4px #000",
        "box-shadow: 0 0 3px #f00",
        "border-radius: 50%; box-shadow: 0 0 50px #00f",
        "border-radius: 16px; box-shadow: inset 0 4px 12px #000",
        "border-radius: 20px; background-image: linear-gradient(135deg, #2f6bff, #7a3cff 60%, #ff5c8a)",
        "background-image: linear-gradient(to right, #f00 50%, #00f 50%)",
        "background-image: radial-gradient(#f00 50%, #00f 50%)",
        "background-image: linear-gradient(#f008, #0000)",
        "border-radius: 80% 0; box-shadow: 0 0 12px #000",
        "border-radius: 80% 0; box-shadow: inset 0 0 12px #000",
        "border-radius: 24px 4px; box-shadow: 0 0 12px #000",
        "background-image: linear-gradient(to right, #f00 1px, #fff 1px); background-size: 4px 4px",
        "background-image: linear-gradient(to right, #f00 1px, #fff 1px, #fff 300px, #00f 300px, #00f 301px, #fff 301px); background-size: 9000px 100%",
        "background-image: radial-gradient(#ff0, #00f8 70%, #0f0)",
        "background-image: linear-gradient(45deg, #000, #fff); background-size: 40px 30px",
    ] {
        let shot = |extra: &str| {
            let css = format!("body {{ margin: 60px }} div {{ width: 180px; height: 120px; {css}; {extra} }}");
            let mut ui = rakit::ui::Ui::new(Box::new(rakit::fonts::FileFonts::new().with_system()));
            ui.set_loader(Box::new(move |p| Ok(if p.ends_with(".html") { "<!DOCTYPE html><html><head><link rel='stylesheet' href='s.css'></head><body><div></div></body></html>".into() } else { css.clone().into() })));
            ui.set_viewport(300.0, 240.0, 2.0);
            ui.load("p.html").unwrap();
            ui.update(0.0);
            ui.snapshot(&mut rakit::raster::Raster::default()).unwrap()
        };
        let (a, b) = (shot(""), shot("transform: rotate(0.0001deg)"));
        if css.contains("to right, #f00 50%") {
            for p in [&a, &b] {
                let at = |x: u32| p.pixel(x * 2, 240).map(|p| (p.red(), p.blue())).unwrap();
                assert_eq!((at(100), at(200)), ((255, 0), (0, 255)));
            }
        }
        let d: Vec<u32> = a.data().iter().zip(b.data()).map(|(a, b)| a.abs_diff(*b) as u32).collect();
        let (mean, worst) = (d.iter().sum::<u32>() as f32 / d.len() as f32, d.iter().max().unwrap());
        println!("{css}: в среднем {mean:.3}, хуже всего {worst}");
        // Общий путь приближает размытие тремя средними, формула точнее:
        // на пологих краях больших теней расходятся несколько единиц.
        if mean >= 0.6 || *worst >= 16 {
            bad.push(format!("{css}: {mean} {worst}"));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Большая тень не обрезается краем плитки: ни у коробки, ни у уменьшенного текста.
#[test]
fn big_shadows_are_not_cut() {
    use rakit::tiles::{flatten, Tiles};
    use std::sync::Arc;
    for css in ["width: 100px; height: 100px; box-shadow: 0 0 300px #000", "font-size: 80px; transform: scale(.5); text-shadow: 0 0 200px #000"] {
        let css = format!("body {{ margin: 200px }} div {{ {css} }}");
        let mut ui = rakit::ui::Ui::new(Box::new(rakit::fonts::FileFonts::new().with_system()));
        ui.set_loader(Box::new(move |p| Ok(if p.ends_with(".html") { "<!DOCTYPE html><html><head><link rel='stylesheet' href='s.css'></head><body><div>text</div></body></html>".into() } else { css.clone().into() })));
        ui.set_viewport(500.0, 500.0, 2.75);
        ui.load("p.html").unwrap();
        ui.update(0.0);
        let whole = ui.snapshot(&mut Raster::default()).unwrap();
        let ops = ui.compose(&mut Tiles::default(), &mut Arc::new);
        let mut pix = rakit::raster::Pixmap::new(whole.width(), whole.height()).unwrap();
        pix.data_mut().fill(255);
        flatten(&ops, &mut pix, 2.75);
        let worst = whole.data().iter().zip(pix.data()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        println!("хуже всего {worst}");
        assert!(worst <= 6, "{worst}");
    }
}

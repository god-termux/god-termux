//! Сверка раскладки с рамками, которые записал Chrome.
mod common;
use common::*;

/// Страницы более нового upstream: в версии из foxy этих возможностей нет.
const NEWER: &[&str] = &[
    "aspect_ratio", "cascade_rules", "content_sizes", "grid_alignment", "grid_auto_repeat", "grid_baselines", "grid_flow", "grid_tracks",
    "inline_flex", "inline_grid", "logical_sides", "math_functions",
];

const TOLERANCE: f32 = 0.1;

fn check(name: &str) -> Vec<String> {
    let want = read(&format!("browser/{name}.boxes.txt"));
    let mut lines = want.lines();
    let size: Vec<f32> = lines.next().unwrap().split(' ').skip(1).map(|n| n.parse().unwrap()).collect();
    let (mut ui, doc) = fixture(name, (size[0], size[1]));
    let mut bad: Vec<String> = ui.take_diagnostics().iter().map(|d| format!("{}:{}: {}", d.pos.line, d.pos.col, d.message)).collect();
    if let Ok(changes) = std::fs::read_to_string(root().join(format!("browser/{name}.changes.txt"))) {
        for l in changes.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            change(&mut ui, doc, l);
        }
        ui.update(0.0);
    }
    let near = |a: f32, b: f32, t: f32| (a - b).abs() <= t;
    // Chrome записал ширину текста с многоточием, а у нас он режется при рисовании.
    let cut = name == "text_flex";
    let texts = ui.all_text_rects(doc);
    for line in lines {
        let mut w = line.split(' ');
        let id = w.next().unwrap();
        let rest: Vec<&str> = w.collect();
        if id == "#scroll" {
            let e = ui.find(doc, rest[0]).unwrap();
            let v: Vec<f32> = rest[1..].iter().map(|n| n.parse().unwrap()).collect();
            let (s, size) = (ui.scroll(e).unwrap(), ui.scroll_size(e).unwrap());
            if !(near(s.0, v[0], TOLERANCE) && near(s.1, v[1], TOLERANCE) && near(size.0, v[2], 1.1) && near(size.1, v[3], 1.1)) {
                bad.push(format!("прокрутка {}: {s:?} {size:?}, а нужно {v:?}", rest[0]));
            }
            continue;
        }
        if id == "#text" {
            let v: Vec<f32> = rest.iter().map(|n| n.parse().unwrap()).collect();
            let ok = texts.iter().any(|r| near(r.x, v[0], 0.6) && near(r.y, v[1], 1.0) && (near(r.w, v[2], 0.6) || cut && r.w > v[2]) && near(r.h, v[3], 1.0));
            if !ok {
                let far = |r: &&rakit::layout::R| ((r.x - v[0]).abs() + (r.y - v[1]).abs()) as i32;
                bad.push(format!("нет текста {v:?}, ближе всего {:?}", texts.iter().min_by_key(far)));
            }
            continue;
        }
        let got = ui.find(doc, id).and_then(|e| ui.bounds(e));
        let ok = match (&got, rest[0]) {
            (None, "none") => true,
            (Some(r), n) if n != "none" => {
                let v: Vec<f32> = rest.iter().map(|n| n.parse().unwrap()).collect();
                near(r.x, v[0], TOLERANCE) && near(r.y, v[1], TOLERANCE) && near(r.w, v[2], TOLERANCE) && near(r.h, v[3], TOLERANCE)
            }
            _ => false,
        };
        if !ok {
            bad.push(format!("{id}: {}, а нужно {}", got.map_or("none".into(), |r| format!("{} {} {} {}", r.x, r.y, r.w, r.h)), rest.join(" ")));
        }
    }
    bad
}

#[test]
fn boxes_match_chrome() {
    let only = std::env::var("ONLY").unwrap_or_default();
    let show = std::env::var("SHOW").ok().and_then(|n| n.parse().ok()).unwrap_or(4);
    let mut names: Vec<String> = std::fs::read_dir(root().join("browser"))
        .unwrap()
        .filter_map(|f| f.unwrap().file_name().to_str()?.strip_suffix(".boxes.txt").map(Into::into))
        .filter(|n: &String| n.contains(&only))
        .collect();
    names.sort();
    let (mut failed, mut broken) = (0, false);
    for name in &names {
        let bad = std::panic::catch_unwind(|| check(name)).unwrap_or_else(|_| vec!["паника".into()]);
        if !bad.is_empty() {
            failed += 1;
            broken |= !NEWER.contains(&&**name);
            println!("== {name}: {}", bad.len());
            bad.iter().take(show).for_each(|b| println!("   {b}"));
        }
    }
    println!("совпало {} из {}", names.len() - failed, names.len());
    assert!(!broken);
}

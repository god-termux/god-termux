//! Переходы, навигация и селекторы против записей Chrome.
mod common;
use common::*;
use rakit::value::{Affine, TransformOp};
use rakit::Dir;

/// Делит значение на числа и текст между ними.
fn split(v: &str) -> (Vec<f64>, Vec<String>) {
    let (mut nums, mut texts, mut text, mut num) = (vec![], vec![], String::new(), String::new());
    for c in v.chars().chain([' ']) {
        let part = c.is_ascii_digit() || c == '.' || (c == '-' && num.is_empty()) || (c == 'e' && !num.is_empty());
        if part {
            num.push(c);
            continue;
        }
        if !num.is_empty() {
            let s = std::mem::take(&mut num);
            match s.parse() {
                Ok(n) => {
                    nums.push(n);
                    texts.push(std::mem::take(&mut text));
                }
                Err(_) => text.push_str(&s),
            }
        }
        text.push(c);
    }
    texts.push(text);
    (nums, texts)
}
fn same(a: &str, b: &str) -> bool {
    let ((x, s), (y, t)) = (split(a), split(b));
    let mut channel = -1;
    x.len() == y.len()
        && s.iter().zip(&t).enumerate().all(|(i, (s, t))| s == t || i > 0 && x[i - 1] == 0.0 && y[i - 1] == 0.0)
        && x.iter().zip(&y).enumerate().all(|(i, (x, y))| {
            channel = if s[i].ends_with("rgb(") || s[i].ends_with("rgba(") { 0 } else if channel >= 0 { channel + 1 } else { -1 };
            if channel > 0 && s[i].contains(')') {
                channel = -1;
            }
            let near = if (0..3).contains(&channel) { 1.0 } else { 0.05 + 0.002 * y.abs() };
            (x - y).abs() <= near
        })
}

#[test]
fn transitions_match_chrome() {
    let (mut ui, doc) = fixture("transitions", (800.0, 513.0));
    for l in read("browser/transitions.changes.txt").lines().filter(|l| !l.is_empty()) {
        change(&mut ui, doc, l);
    }
    ui.update(0.0);
    let (mut now, mut bad, mut count) = (0.0f64, vec![], 0);
    for line in read("browser/transitions.values.txt").lines().skip(1) {
        let mut w = line.splitn(4, ' ');
        let time: f64 = w.next().unwrap().parse().unwrap();
        let (id, prop, mut want) = (w.next().unwrap(), w.next().unwrap(), w.next().unwrap().to_string());
        if time > now {
            ui.update((time - now) as f32);
            now = time;
        }
        let e = ui.find(doc, id).unwrap();
        let mut got = ui.computed(e, prop).unwrap_or_else(|| panic!("нет свойства {prop}"));
        if prop == "transform" {
            let r = ui.rect(e).unwrap();
            let ops: &[TransformOp] = &ui.style(e).unwrap().transform.clone();
            let m = Affine::of(ops, r.w, r.h).0.map(rakit::show::number);
            got = format!("matrix({})", m.join(", "));
            want = want.replace("none", "matrix(1, 0, 0, 1, 0, 0)");
        }
        count += 1;
        if !same(&got, &want) {
            bad.push(format!("{line}: у нас {got}"));
        }
    }
    assert!(count > 150);
    assert!(bad.is_empty(), "{} из {count}:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn focus_moves_as_in_chrome() {
    let mut bad = vec![];
    for name in ["nav_grid", "nav_menu", "nav_order"] {
        let (mut ui, doc) = fixture(name, (800.0, 513.0));
        ui.update(0.0);
        for (step, line) in read(&format!("browser/{name}.focus.txt")).lines().enumerate() {
            let (key, want) = line.split_once(' ').unwrap();
            match key {
                "next" => ui.navigate_order(true),
                "previous" => ui.navigate_order(false),
                "up" => ui.navigate(Dir::Up),
                "down" => ui.navigate(Dir::Down),
                "left" => ui.navigate(Dir::Left),
                "right" => ui.navigate(Dir::Right),
                k => panic!("{k}"),
            };
            ui.update(0.0);
            let got = ui.focused_element().and_then(|e| ui.attribute(e, "id")).unwrap_or("none").to_string();
            if got != want {
                bad.push(format!("{name}, шаг {}: {key} -> {got}, а нужно {want}", step + 1));
            }
        }
        let _ = doc;
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn selectors_match_chrome() {
    let mut ui = new_ui(800.0, 513.0);
    let doc = open(&mut ui, "browser/selectors.html");
    ui.update(0.0);
    let (mut bad, mut count) = (vec![], 0);
    for (sel, want) in read("browser/selectors.matches.txt").lines().filter_map(|l| l.split_once('\t')) {
        count += 1;
        let got = match ui.query_all(doc, sel) {
            Err(_) => "invalid".into(),
            Ok(v) => v.iter().map(|e| ui.attribute(*e, "id").or(ui.tag(*e)).unwrap_or("?").to_string()).collect::<Vec<_>>().join(" "),
        };
        if got != want {
            bad.push(format!("{sel}: {got}, а нужно {want}"));
        }
    }
    assert!(count > 300);
    assert!(bad.is_empty(), "{} из {count}:\n{}", bad.len(), bad.join("\n"));
}

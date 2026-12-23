//! Отсечение невидимого не меняет картинку: каждая страница рисуется с ним и без него.
#![cfg(feature = "raster")]
use rakit::{fonts::FileFonts, raster::Raster, ui::Ui};

#[test]
fn hidden_parts_do_not_matter() {
    let dir = format!("{}/tests/browser", env!("CARGO_MANIFEST_DIR"));
    let mut pages: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "html")).collect();
    pages.sort();
    assert!(pages.len() > 40, "{}", pages.len());
    let shifted = "<!DOCTYPE html><html><head><link rel='stylesheet' href='own.css'></head><body><div class=a><div class=t>turned</div><div class=n>far</div><div class=b></div><div class=c><p>text</p><p>text</p><p>text</p><div class=f>fixed</div></div></div></body></html>";
    let css = "body { margin: 0; height: 100vh; overflow-y: auto } .a { height: 2000px; position: relative } .t { margin-top: 500px; transform: translateY(-420px) rotate(20deg); width: 90px; box-shadow: 0 0 30px #f00 }
        .n { margin-left: 390px; white-space: nowrap; margin-top: -30px } .b { position: absolute; top: 1500px; left: 10px; width: 80px; height: 40px; box-shadow: 0 -1300px 0 #00f } .c { margin-top: 900px; opacity: 0.5 } .f { position: fixed; top: 100px; left: 50px }";
    let mut shots = 0;
    for path in pages.iter().map(|p| p.to_string_lossy().into_owned()).chain(["own.html".into()]) {
        let mut ui = Ui::new(Box::new(FileFonts::new().with_system()));
        ui.set_loader(Box::new(move |p| match p {
            "own.html" => Ok(shifted.into()),
            "own.css" => Ok(css.into()),
            _ => std::fs::read(p),
        }));
        ui.set_viewport(400.0, 300.0, 1.0);
        let Some(doc) = ui.load(&path) else { continue };
        ui.update(0.016);
        let boxes: Vec<_> = ui.query_all(doc, "*").unwrap_or_default().into_iter().filter(|e| ui.scroll(*e).is_some()).collect();
        for step in [0.0, 37.0, 210.0, 900.0] {
            for e in &boxes {
                ui.set_scroll(*e, step / 3.0, step);
            }
            ui.update(0.016);
            let a = ui.snapshot(&mut Raster::default()).unwrap();
            ui.paint_hidden = true;
            let b = ui.snapshot(&mut Raster::default()).unwrap();
            ui.paint_hidden = false;
            let bad = a.data().iter().zip(b.data()).filter(|(a, b)| a != b).count();
            assert_eq!(bad, 0, "{path}, прокрутка {step}");
            shots += 1;
        }
    }
    assert!(shots > 150, "{shots}");
}

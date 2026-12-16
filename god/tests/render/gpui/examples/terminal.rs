use gpui::*;
use gpui_wgpu::{CosmicTextSystem, WgpuHeadlessRenderer};
use std::{cell::RefCell, rc::Rc, sync::Arc, time::Instant};

struct Shared(Rc<RefCell<WgpuHeadlessRenderer>>);
impl PlatformHeadlessRenderer for Shared {
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.0.borrow().sprite_atlas()
    }
    fn render_scene(&mut self, s: &Scene, z: Size<DevicePixels>) -> anyhow::Result<()> {
        self.0.borrow_mut().render_scene(s, z)
    }
    fn render_scene_to_image(
        &mut self,
        s: &Scene,
        z: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        self.0.borrow_mut().render_scene_to_image(s, z)
    }
}
struct Terminal {
    top: usize,
    family: SharedString,
}
impl Render for Terminal {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let top = self.top;
        let family = self.family.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let scale = window.scale_factor();
                window.paint_quad(fill(bounds, rgb(0x101820)));
                for row in 0..40 {
                    let n = top + row;
                    let mut text =
                        format!("{n:04}  $ cargo test | Привет, мир!  [ok] 0123456789  ");
                    text.push_str(&"=".repeat(80 - text.chars().count()));
                    let run = TextRun {
                        len: text.len(),
                        font: font(family.clone()),
                        color: rgb(if n % 2 == 0 { 0x71e0af } else { 0xe0e8ff }).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = window.text_system().shape_line(
                        text.into(),
                        px(13. / scale),
                        &[run],
                        Some(px(12. / scale)),
                    );
                    line.paint(
                        point(px(0.), px(row as f32 * 16. / scale)),
                        px(16. / scale),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    )
                    .unwrap();
                }
            },
        )
        .size_full()
    }
}
struct AdapterLog;
impl log::Log for AdapterLog {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record<'_>) {
        if r.target().contains("wgpu_context") || r.level() == log::Level::Error {
            eprintln!("{}", r.args());
        }
    }
    fn flush(&self) {}
}

fn main() {
    log::set_logger(&AdapterLog).unwrap();
    log::set_max_level(log::LevelFilter::Info);

    let fonts = Arc::new(CosmicTextSystem::new_without_system_fonts(
        "Droid Sans Mono",
    ));
    fonts
        .add_fonts(vec![
            std::fs::read("/system/fonts/DroidSansMono.ttf")
                .unwrap()
                .into(),
        ])
        .unwrap();
    let family: SharedString = fonts.all_font_names().first().unwrap().clone().into();
    println!("Font {family}");
    let gpu = Rc::new(RefCell::new(WgpuHeadlessRenderer::new().unwrap()));
    let shared = gpu.clone();
    let platform = bench_platform(
        Some(Box::new(move || Ok(Some(Box::new(Shared(shared.clone())))))),
        fonts,
    );
    let mut criterion = criterion::Criterion::default()
        .with_measurement(BenchMeasurement::new(criterion::measurement::WallTime))
        .configure_from_args();
    criterion.bench_function("terminal", |b| {
        let mut app = BenchAppContext::new(platform.clone(), Some("terminal"), b);
        let handle = app.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(480.), px(320.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|_| Terminal {
                        top: 0,
                        family: family.clone(),
                    })
                },
            )
            .unwrap()
        });
        app.bench_iter(|app| {
            let mut times = Vec::new();
            let mut last = None;
            for frame in 0..150 {
                let start = Instant::now();
                app.update(|cx| {
                    handle
                        .update(cx, |view, window, _| {
                            view.top = frame;
                            window.refresh();
                        })
                        .unwrap()
                });

                let image = app.update(|cx| {
                    cx.update_window(handle.into(), |_, w, cx| {
                        w.draw(cx).clear(cx);
                        let scene = w.rendered_scene();
                        assert!(
                            scene.monochrome_sprites.len() + scene.subpixel_sprites.len() > 2000
                        );
                        gpu.borrow_mut()
                            .render_scene_to_image(
                                scene,
                                size(DevicePixels(960), DevicePixels(640)),
                            )
                            .unwrap()
                    })
                    .unwrap()
                });
                let ms = start.elapsed().as_secs_f64() * 1000.;
                if frame >= 30 {
                    times.push(ms);
                }
                if frame == 0 {
                    image.save("gpui/target/terminal.png").unwrap();
                }
                for row in 0..40 {
                    for col in [0, 79] {
                        assert!(
                            (row * 16..row * 16 + 16).any(|y| (col * 12..col * 12 + 12)
                                .any(|x| image.get_pixel(x, y)[1] > 100)),
                            "missing glyph at row {row} col {col}"
                        );
                    }
                    assert!(
                        (row * 16..row * 16 + 16)
                            .any(|y| (0..960).any(|x| image.get_pixel(x, y)[1] > 100))
                    );
                }

                if let Some(prev) = last {
                    assert_ne!(prev, image.as_raw()[..960 * 16 * 4].to_vec());
                }
                last = Some(image.as_raw()[..960 * 16 * 4].to_vec());
            }
            times.sort_by(f64::total_cmp);
            println!(
                "GPUI text 80x40 median_ms={:.3} p95_ms={:.3}",
                (times[59] + times[60]) / 2.,
                times[113]
            );
        });
        app.teardown();
    });
}

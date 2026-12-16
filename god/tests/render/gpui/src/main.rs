use gpui::{
    BorderStyle, Bounds, ContentMask, Corners, DevicePixels, Edges, Hsla, PlatformHeadlessRenderer,
    Point, Quad, Scene, Size, rgb,
};
use gpui_wgpu::WgpuHeadlessRenderer;
use std::time::Instant;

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
    let mut renderer = WgpuHeadlessRenderer::new().expect("GPUI headless device");
    let size = Size {
        width: DevicePixels(960),
        height: DevicePixels(640),
    };
    let mut times = Vec::new();
    for frame in 0..150 {
        let start = Instant::now();
        let mut scene = Scene::default();
        for i in 0..3200 {
            let bounds = Bounds {
                origin: Point {
                    x: (((i % 80) * 12) as f32).into(),
                    y: (((i / 80) * 16) as f32).into(),
                },
                size: Size {
                    width: 12f32.into(),
                    height: 16f32.into(),
                },
            };
            let color: Hsla = rgb(if (i + frame) % 2 == 0 {
                0x336699
            } else {
                0xcc9933
            })
            .into();
            scene.insert_primitive(Quad {
                order: 0,
                border_style: BorderStyle::Solid,
                bounds,
                content_mask: ContentMask { bounds },
                background: color.into(),
                border_color: color,
                corner_radii: Corners::default(),
                border_widths: Edges::default(),
            });
        }
        scene.finish();
        let image = renderer
            .render_scene_to_image(&scene, size)
            .expect("GPUI readback");
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        for i in 0..3200 {
            let actual = image.get_pixel((i % 80) * 12 + 6, (i / 80) * 16 + 8).0;
            let expected = if (i + frame) % 2 == 0 {
                [51, 102, 153, 255]
            } else {
                [204, 153, 51, 255]
            };
            assert!(
                actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 3),
                "frame {frame} cell {i}: {actual:?}"
            );
        }
        if frame >= 30 {
            times.push(elapsed);
        }
    }
    times.sort_by(f64::total_cmp);
    println!(
        "GPUI frames=120 median_ms={:.3} p95_ms={:.3}",
        (times[59] + times[60]) / 2.,
        times[113]
    );
}

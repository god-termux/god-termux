//! Functional GPU check. Compare every output channel with full redraw in a separate process.
use gpui::{
    point, px, rgba, AtlasKey, Bounds, ContentMask, Corners, DevicePixels, ImageId, Path,
    PlatformHeadlessRenderer, PolychromeSprite, Quad, RenderImageParams, ScaledPixels, Scene, Size,
};
use gpui_wgpu::WgpuHeadlessRenderer;
use std::{borrow::Cow, io::Write, process::Command};

struct Events;
impl log::Log for Events {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        m.target() == "gpui_retained"
    }
    fn log(&self, r: &log::Record<'_>) {
        if self.enabled(r.metadata()) {
            eprintln!("{}", r.args());
        }
    }
    fn flush(&self) {}
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<ScaledPixels> {
    Bounds {
        origin: point(x.into(), y.into()),
        size: Size {
            width: w.into(),
            height: h.into(),
        },
    }
}
fn quad(bounds: Bounds<ScaledPixels>, color: u32) -> Quad {
    Quad {
        bounds,
        content_mask: ContentMask { bounds },
        background: rgba(color).into(),
        ..Default::default()
    }
}
fn triangle(x: f32, color: u32) -> Path<ScaledPixels> {
    let mut p = Path::new(point(px(x), px(8.)));
    p.line_to(point(px(x + 18.), px(20.)));
    p.line_to(point(px(x), px(32.)));
    let mut p = p.scale(1.);
    p.color = rgba(color).into();
    p.content_mask.bounds = rect(0., 0., 192., 128.);
    p
}
fn draw() {
    log::set_logger(&Events).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    let mut gpu = WgpuHeadlessRenderer::new().unwrap();
    let mut out = std::io::stdout().lock();
    let atlas = gpu.sprite_atlas();
    let key = AtlasKey::Image(RenderImageParams {
        image_id: ImageId(17),
        frame_index: 0,
    });
    for n in 0..31 {
        let (w, h) = if (12..15).contains(&n) {
            (128, 96)
        } else {
            (192, 128)
        };
        let screen = rect(0., 0., w as f32, h as f32);
        let mut scene = Scene::default();
        scene.insert_primitive(quad(screen, if n == 17 { 0x315172a0 } else { 0x101216ff }));
        scene.insert_primitive(quad(rect(40., 40., 6., 6.), 0xff00ffff));
        scene.insert_primitive(quad(
            rect(36., 36., 24., 24.),
            if n == 10 { 0x2050a080 } else { 0x2050a0ff },
        ));
        let mut clipped = quad(rect(-60., -60., 260., 200.), 0x90c02090);
        clipped.content_mask.bounds = rect(65.25, 34.75, 34.25, 15.75);
        clipped.corner_radii = Corners::all(12f32.into());
        scene.insert_primitive(clipped);
        clipped.content_mask.bounds = rect(72., 56., 21., 16.);
        scene.insert_primitive(clipped);
        if n < 20 {
            scene.insert_primitive(triangle(8., if n == 9 { 0xff8030ff } else { 0x3050ffff }));
        } else if n == 20 || n == 21 || n == 30 {
            // Fractional, masked curves before and after eight frames without paths.
            let mut path = Path::new(point(px(112.25), px(7.75)));
            path.curve_to(point(px(142.5), px(30.25)), point(px(154.75), px(5.5)));
            path.line_to(point(px(112.25), px(30.25)));
            let mut path = path.scale(1.);
            path.color = rgba(0xba9080dc).into();
            path.content_mask.bounds = rect(115.25, 10.25, 32.5, 21.5);
            scene.insert_primitive(path);
        }
        scene.insert_primitive(quad(rect(12., 14., 92., 12.), 0x12fa2030));
        if n < 20 {
            scene.insert_primitive(triangle(if n == 11 { 12. } else { 82. }, 0x5050f0aa));
        }
        if n == 8 {
            atlas.remove(&key);
        }
        let tile = atlas
            .get_or_insert_with(key.clone(), &mut || {
                Ok(Some((
                    Size {
                        width: DevicePixels(2),
                        height: DevicePixels(2),
                    },
                    Cow::Owned(if n < 8 {
                        vec![40, 100, 180, 255].repeat(4)
                    } else {
                        vec![180, 80, 30, 255].repeat(4)
                    }),
                )))
            })
            .unwrap()
            .unwrap();
        scene.insert_primitive(PolychromeSprite {
            order: 0,
            pad: 0,
            tile,
            grayscale: false.into(),
            opacity: 1.,
            bounds: rect(7., 38., 16., 16.),
            content_mask: ContentMask { bounds: screen },
            corner_radii: Default::default(),
        });
        if n != 4 && n != 16 {
            let x = if n < 3 { 8. } else { 18. };
            scene.insert_primitive(quad(rect(x, 65., 3., 15.), 0xffea00ff));
        }
        if (5..=14).contains(&n) {
            scene.insert_primitive(quad(screen, 0x10101060));
            scene.insert_primitive(quad(rect(34. + n as f32, 32., 54., 36.), 0x884433c0));
        }
        scene.finish();
        let img = gpu
            .render_scene_to_image(
                &scene,
                Size {
                    width: DevicePixels(w),
                    height: DevicePixels(h),
                },
            )
            .unwrap();
        out.write_all(img.as_raw()).unwrap();
    }

    // Force growth beyond 2 MiB, then sample both sides of the shrink threshold.
    let size = Size {
        width: DevicePixels(16),
        height: DevicePixels(16),
    };
    let mut scene = Scene::default();
    scene
        .quads
        .resize(14_000, quad(rect(1., 1., 1., 1.), 0x80706080));
    for n in 0..=121 {
        if n == 1 {
            scene.clear();
            scene.insert_primitive(quad(rect(2., 2., 8., 8.), 0xff1080ff));
        }
        if n == 0 || n >= 120 {
            let img = gpu.render_scene_to_image(&scene, size).unwrap();
            out.write_all(img.as_raw()).unwrap();
        } else {
            gpu.render_scene(&scene, size).unwrap();
        }
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("draw") {
        return draw();
    }
    let render = |config| {
        let result = Command::new(std::env::current_exe().unwrap())
            .arg("draw")
            .env("GPUI_BENCH_CONFIG", config)
            .output()
            .unwrap();
        let events = String::from_utf8_lossy(&result.stderr);
        assert!(result.status.success(), "{events}");
        if config == "retained=1" {
            for expected in [
                "icons reused",
                "layer Rect",
                "layer Unchanged",
                "packed atlas",
                "mixed quad run",
                "instance group reused",
                "idle atlas released",
                "instance buffer trimmed to 2097152",
            ] {
                assert!(events.contains(expected), "missing {expected}: {events}");
            }
        }
        assert_eq!(
            result.stdout.len(),
            (28 * 192 * 128 + 3 * 128 * 96 + 3 * 16 * 16) * 4
        );
        result.stdout
    };
    let a = render("retained=0");
    let b = render("retained=1");
    let (i, max) = a
        .iter()
        .zip(&b)
        .map(|(x, y)| x.abs_diff(*y))
        .enumerate()
        .max_by_key(|x| x.1)
        .unwrap();
    assert!(
        max <= 1,
        "channel {i} reference={} retained={} delta={max}",
        a[i],
        b[i]
    );
    println!(
        "34 frames compared, {} pixels, maximum channel difference {max}",
        a.len() / 4
    );
}

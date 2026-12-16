//! Compare the specialized pipelines against the general shader on the actual GPU.
//! Separate processes isolate the renderer's OnceLock settings.
use gpui::{
    rgba, BorderStyle, Bounds, ContentMask, Corners, DevicePixels, Edges, PlatformHeadlessRenderer,
    Point, Quad, ScaledPixels, Scene, Size,
};
use gpui_wgpu::WgpuHeadlessRenderer;
use std::{io::Write, process::Command};

fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<ScaledPixels> {
    Bounds {
        origin: Point {
            x: x.into(),
            y: y.into(),
        },
        size: Size {
            width: w.into(),
            height: h.into(),
        },
    }
}

fn draw() {
    let mut renderer = WgpuHeadlessRenderer::new().unwrap();
    let size = Size {
        width: DevicePixels(192),
        height: DevicePixels(128),
    };
    let screen = rect(0., 0., 192., 128.);
    let mut output = std::io::stdout().lock();
    for case in 0..4 {
        let mut scene = Scene::default();
        let mut base = Quad {
            order: 0,
            border_style: BorderStyle::Solid,
            bounds: screen,
            content_mask: ContentMask { bounds: screen },
            background: rgba(0x101216ff).into(),
            border_color: rgba(0xffab4090).into(),
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        };
        match case {
            1 => base.content_mask.bounds = rect(30., 0., 162., 128.),
            2 => base.background = rgba(0x64235480).into(),
            3 => base.bounds = rect(1., 1., 190., 126.),
            _ => {}
        }
        scene.insert_primitive(base);
        for i in 0..12 {
            let mut q = base;
            q.bounds = rect(
                2.25 + (i % 4) as f32 * 46.,
                3.75 + (i / 4) as f32 * 40.,
                50.5,
                42.,
            );
            q.content_mask.bounds = if i == 6 {
                rect(110., 50., 25., 35.)
            } else {
                screen
            };
            q.background = rgba(if i % 2 == 0 { 0x2468ac80 } else { 0x703591ff }).into();
            q.corner_radii = Corners::all([0f32, 2., 9.5, 20.][i % 4].into());
            q.border_widths = Edges::all([0f32, 1.25, 5.][i / 4].into());
            if i == 9 {
                q.border_style = BorderStyle::Dashed;
            }
            if i == 10 {
                q.corner_radii.top_right = 0f32.into();
            }
            if i == 11 {
                q.border_widths.bottom = 2f32.into();
            }
            scene.insert_primitive(q);
        }
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, size).unwrap();
        output.write_all(image.as_raw()).unwrap();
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
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(result.stdout.len(), 4 * 192 * 128 * 4);
        result.stdout
    };
    let reference = render("uniform=0\nclear=0");
    let optimized = render("uniform=1\nclear=1");
    let max_diff = reference
        .iter()
        .zip(&optimized)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(max_diff <= 1, "maximum channel difference {max_diff}");
    println!("4 scenes, 98304 pixels, maximum channel difference {max_diff}");
}

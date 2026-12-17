//! Vulkan offscreen benchmark. No Android window, presentation or per-frame CPU wait.
//! GPUI_BENCH_CONFIG should contain timestamps=1 and optional clear/uniform overrides.
use gpui::{
    rgba, BorderStyle, Bounds, ContentMask, Corners, DevicePixels, Edges, PlatformHeadlessRenderer,
    Point, Quad, Scene, Size,
};
use gpui_wgpu::{WgpuHeadlessRenderer, PROBE};
use std::{sync::Mutex, time::Duration};

static SAMPLES: Mutex<Vec<u64>> = Mutex::new(Vec::new());

fn record(name: &'static str, elapsed: Duration) {
    if name == "gpu.2c timestamp" {
        SAMPLES.lock().unwrap().push(elapsed.as_nanos() as u64);
    }
}

fn main() {
    let _ = PROBE.set(record);
    let mut renderer = WgpuHeadlessRenderer::new().unwrap();
    for (case, width, height, layers, radius, border) in [
        ("blank40", 432, 957, 0, 0., 0.),
        ("blank", 1080, 2392, 0, 0., 0.),
        ("rr5", 1080, 2392, 5, 60., 0.),
        ("bb5", 1080, 2392, 5, 0., 2.),
        ("round5", 1080, 2392, 5, 60., 2.),
    ] {
        let size = Size {
            width: DevicePixels(width),
            height: DevicePixels(height),
        };
        let bounds = Bounds {
            origin: Point::default(),
            size: Size {
                width: (width as f32).into(),
                height: (height as f32).into(),
            },
        };
        let mut scene = Scene::default();
        for i in 0..=layers {
            scene.insert_primitive(Quad {
                order: 0,
                border_style: BorderStyle::Solid,
                bounds,
                content_mask: ContentMask { bounds },
                background: rgba(if i == 0 { 0x101216ff } else { 0x40608040 }).into(),
                border_color: rgba(0x80a0c0ff).into(),
                corner_radii: Corners::all(if i == 0 { 0f32 } else { radius }.into()),
                border_widths: Edges::all(if i == 0 { 0f32 } else { border }.into()),
            });
        }
        scene.finish();
        // Readback drains outstanding work at the boundaries only.
        renderer.render_scene_to_image(&scene, size).unwrap();
        SAMPLES.lock().unwrap().clear();
        for _ in 0..120 {
            renderer.render_scene(&scene, size).unwrap();
            if SAMPLES.lock().unwrap().len() >= 32 {
                break;
            }
        }
        renderer.render_scene_to_image(&scene, size).unwrap();
        let mut samples = SAMPLES.lock().unwrap();
        assert!(
            samples.len() >= 8,
            "insufficient GPU timestamps ({})",
            samples.len()
        );
        let samples = &mut samples[4..];
        samples.sort_unstable();
        println!(
            "{case} n={} gpu_median_ms={:.3} gpu_p95_ms={:.3}",
            samples.len(),
            samples[samples.len() / 2] as f64 / 1e6,
            samples[(samples.len() - 1) * 95 / 100] as f64 / 1e6
        );
    }
}

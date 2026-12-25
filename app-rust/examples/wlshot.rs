//! Композитор терминала без экрана: запускает программу, считает кадры и сохраняет снимок окна.
//!
//! wlshot РАЗМЕР СЕКУНД СНИМОК.ppm ПРОГРАММА [АРГУМЕНТЫ...]
//! Размер в пикселях, например 1080x1956. С `WLSHOT_GPU=1` каждый кадр рисует тот же
//! рисовальщик, что и в приложении. С `GOD_DMABUF=0` буферы видеокарты не принимаются.
#[allow(dead_code)]
#[path = "../src/i18n.rs"]
mod i18n;
#[allow(dead_code)]
#[path = "../src/wayland/keys.rs"]
mod keys;
#[allow(dead_code)]
#[path = "../src/wayland/server.rs"]
mod server;

use server::{Command, Event, Layer, WindowId};
use gpui::{
    point, size, AtlasKey, Bounds, ContentMask, DevicePixels, ImageId, PlatformHeadlessRenderer, PolychromeSprite,
    RenderImageParams, ScaledPixels, Scene, Size,
};
use gpui_wgpu::{
    external::{self, ExternalFrame},
    WgpuHeadlessRenderer,
};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    env,
    error::Error,
    fs, process,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, LazyLock, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

/// Плотность экрана телефона: столько же пикселей в точке даёт терминал.
const SCALE: f64 = 2.0;

pub struct Picture {
    size: (usize, usize),
    /// Точки кадра. Кадр в видеопамяти вместо них знает рисовальщик, по номеру картинки.
    bgra: Option<Vec<u8>>,
    id: ImageId,
}

/// Рисовать ли каждый кадр видеокартой, как это делает приложение.
static GPU: LazyLock<bool> = LazyLock::new(|| env::var_os("WLSHOT_GPU").is_some());

impl Picture {
    fn from_bgra(w: u32, h: u32, bgra: Vec<u8>) -> Option<Self> {
        let size = (w as usize, h as usize);
        (bgra.len() == size.0 * size.1 * 4).then_some(Self { size, bgra: Some(bgra), id: new_id() })
    }

    fn from_gpu(frame: ExternalFrame) -> Option<Self> {
        if !*GPU || !external::ready() {
            return None;
        }
        let (.., w, h) = frame.crop;
        let id = new_id();
        external::show(id, frame);
        Some(Self { size: (w as usize, h as usize), bgra: None, id })
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        external::forget(self.id);
        GONE.lock().unwrap().push(self.id);
    }
}

/// Картинки, которые пора убрать с видеокарты.
static GONE: Mutex<Vec<ImageId>> = Mutex::new(Vec::new());

fn new_id() -> ImageId {
    static LAST: AtomicUsize = AtomicUsize::new(0);
    ImageId(LAST.fetch_add(1, Ordering::Relaxed))
}

fn key(image_id: ImageId) -> AtlasKey {
    RenderImageParams { image_id, frame_index: 0 }.into()
}

/// Рисовальщик приложения без окна.
struct Screen {
    renderer: WgpuHeadlessRenderer,
    size: Size<DevicePixels>,
    frames: u32,
    /// Процессорное время этого потока.
    cpu: Duration,
}

impl Screen {
    fn scene(&mut self, layers: &[Layer]) -> Result<Scene, Box<dyn Error>> {
        let atlas = self.renderer.sprite_atlas();
        for id in GONE.lock().unwrap().drain(..) {
            atlas.remove(&key(id));
        }
        let mut scene = Scene::default();
        let mask = ContentMask { bounds: Bounds::from_corners(point(0.0, 0.0), point(self.size.width.0 as f32, self.size.height.0 as f32)).map(ScaledPixels::from) };
        for layer in layers {
            let picture = &layer.picture;
            let size = size(DevicePixels(picture.size.0 as i32), DevicePixels(picture.size.1 as i32));
            let mut build = || Ok(Some((size, Cow::Borrowed(picture.bgra.as_deref().unwrap_or_default()))));
            let Some(tile) = atlas.get_or_insert_with(key(picture.id), &mut build)? else { continue };
            let [x, y, w, h] = [layer.x, layer.y, layer.w, layer.h].map(|v| (v * SCALE as f32).round());
            let bounds = Bounds::from_corners(point(x, y), point(x + w, y + h)).map(ScaledPixels::from);
            scene.insert_primitive(PolychromeSprite {
                order: 0,
                pad: 0,
                tile,
                grayscale: false.into(),
                opacity: 1.0,
                bounds,
                content_mask: mask,
                corner_radii: Default::default(),
            });
        }
        scene.finish();
        Ok(scene)
    }

    fn draw(&mut self, layers: &[Layer]) -> Result<(), Box<dyn Error>> {
        let start = thread_time();
        let scene = self.scene(layers)?;
        self.renderer.render_scene(&scene, self.size)?;
        self.frames += 1;
        self.cpu += thread_time() - start;
        Ok(())
    }

    fn shot(&mut self, layers: &[Layer]) -> Result<Vec<u8>, Box<dyn Error>> {
        let scene = self.scene(layers)?;
        let image = self.renderer.render_scene_to_image(&scene, self.size)?;
        Ok(image.pixels().flat_map(|p| [p.0[0], p.0[1], p.0[2]]).collect())
    }
}

fn thread_time() -> Duration {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: функция только заполняет переданную структуру.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

#[derive(Default)]
struct Window {
    title: String,
    frames: u32,
    first: Option<Duration>,
    layers: Vec<Layer>,
}

/// Складывает слои на серый фон, как их показал бы терминал.
fn draw(layers: &[Layer], (w, h): (usize, usize)) -> Vec<u8> {
    let mut out = vec![60u8; w * h * 3];
    for layer in layers {
        let [x0, y0, lw, lh] = [layer.x, layer.y, layer.w, layer.h].map(|v| (v as f64 * SCALE).round() as i64);
        let (pw, ph) = layer.picture.size;
        let Some(bgra) = &layer.picture.bgra else { continue };
        for y in y0.max(0)..(y0 + lh).min(h as i64) {
            for x in x0.max(0)..(x0 + lw).min(w as i64) {
                let (px, py) = ((x - x0) as usize * pw / lw as usize, (y - y0) as usize * ph / lh as usize);
                let from = &bgra[(py * pw + px) * 4..][..4];
                let to = &mut out[(y as usize * w + x as usize) * 3..][..3];
                let alpha = from[3] as u32;
                for i in 0..3 {
                    to[i] = ((from[2 - i] as u32 * alpha + to[i] as u32 * (255 - alpha)) / 255) as u8;
                }
            }
        }
    }
    out
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [size, seconds, shot, program, rest @ ..] = &args[..] else {
        return Err("wlshot РАЗМЕР СЕКУНД СНИМОК.ppm ПРОГРАММА [АРГУМЕНТЫ...]".into());
    };
    let (w, h) = size.split_once('x').ok_or("размер вида 1080x1956")?;
    let (w, h): (usize, usize) = (w.parse()?, h.parse()?);
    let limit = Duration::from_secs_f32(seconds.parse()?);

    let dir = env::temp_dir().join(format!("wlshot-{}", process::id()));
    fs::create_dir_all(&dir)?;
    let (tx, events) = mpsc::channel();
    let commands = server::start(&dir.join("wayland-0"), SCALE, move |event| drop(tx.send(event)))?;
    let send = |command| drop(commands.send(command));

    let area = gpui::size(DevicePixels(w as i32), DevicePixels(h as i32));
    let mut screen = match *GPU {
        true => Some(Screen { renderer: WgpuHeadlessRenderer::new()?, size: area, frames: 0, cpu: Duration::ZERO }),
        false => None,
    };
    let start = Instant::now();
    let mut child = process::Command::new(program)
        .args(rest)
        .env("XDG_RUNTIME_DIR", &dir)
        .env("WAYLAND_DISPLAY", dir.join("wayland-0"))
        .env("XDG_SESSION_TYPE", "wayland")
        .env("GSK_RENDERER", "cairo")
        .spawn()?;

    let mut windows: BTreeMap<WindowId, Window> = BTreeMap::new();
    let mut exit = None;
    while start.elapsed() < limit && exit.is_none() {
        for event in events.try_iter() {
            match event {
                Event::Opened(id) => {
                    windows.insert(id, Window::default());
                    send(Command::Resize(id, (w as f64 / SCALE) as i32, (h as f64 / SCALE) as i32));
                    send(Command::Focus(Some(id)));
                }
                Event::Title(id, title) => windows.entry(id).or_default().title = title,
                Event::Frame(id, _, layers) => {
                    let window = windows.entry(id).or_default();
                    window.frames += 1;
                    window.first.get_or_insert(start.elapsed());
                    window.layers = layers;
                    if let Some(screen) = &mut screen {
                        screen.draw(&window.layers)?;
                    }
                }
                Event::Closed(id) => println!("окно {id} закрылось через {:.1} с", start.elapsed().as_secs_f32()),
                Event::Fullscreen(..) => {}
            }
        }
        for &id in windows.keys() {
            send(Command::Shown(id));
        }
        exit = child.try_wait()?;
        thread::sleep(Duration::from_millis(16));
    }
    match exit {
        Some(status) => println!("программа завершилась: {status}"),
        None => println!("программа работает"),
    }
    for (id, window) in &windows {
        let first = window.first.map_or(f32::NAN, |t| t.as_secs_f32());
        println!("окно {id} «{}»: кадров {}, первый через {first:.1} с, слоёв {}", window.title, window.frames, window.layers.len());
    }
    if let Some(window) = windows.values().rev().find(|w| !w.layers.is_empty()) {
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        match &mut screen {
            Some(screen) => ppm.extend(screen.shot(&window.layers)?),
            None => ppm.extend(draw(&window.layers, (w, h))),
        }
        fs::write(shot, ppm)?;
        println!("снимок {shot}");
    }
    if let Some(Screen { frames, cpu, .. }) = screen {
        println!("рисовальщик: кадров {frames}, {:.2} мс процессора на кадр", cpu.as_secs_f64() * 1e3 / f64::from(frames.max(1)));
    }
    let _ = child.kill();
    let _ = child.wait();
    fs::remove_dir_all(&dir)?;
    Ok(())
}

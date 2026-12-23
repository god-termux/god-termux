//! Композитор терминала без экрана: запускает программу, считает кадры и сохраняет снимок окна.
//!
//! wlshot РАЗМЕР СЕКУНД СНИМОК.ppm ПРОГРАММА [АРГУМЕНТЫ...]
//! Размер в пикселях, например 1080x1956.
#[allow(dead_code)]
#[path = "../src/wayland/keys.rs"]
mod keys;
#[allow(dead_code)]
#[path = "../src/wayland/server.rs"]
mod server;

use server::{Command, Event, Layer, WindowId};
use std::{collections::BTreeMap, env, error::Error, fs, process, sync::mpsc, thread, time::{Duration, Instant}};

/// Плотность экрана телефона: столько же пикселей в точке даёт терминал.
const SCALE: f64 = 2.0;

pub struct Picture {
    size: (usize, usize),
    bgra: Vec<u8>,
}

impl Picture {
    fn from_bgra(w: u32, h: u32, bgra: Vec<u8>) -> Option<Self> {
        let size = (w as usize, h as usize);
        (bgra.len() == size.0 * size.1 * 4).then_some(Self { size, bgra })
    }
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
        for y in y0.max(0)..(y0 + lh).min(h as i64) {
            for x in x0.max(0)..(x0 + lw).min(w as i64) {
                let (px, py) = ((x - x0) as usize * pw / lw as usize, (y - y0) as usize * ph / lh as usize);
                let from = &layer.picture.bgra[(py * pw + px) * 4..][..4];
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
        ppm.extend(draw(&window.layers, (w, h)));
        fs::write(shot, ppm)?;
        println!("снимок {shot}");
    }
    let _ = child.kill();
    let _ = child.wait();
    fs::remove_dir_all(&dir)?;
    Ok(())
}

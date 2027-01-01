//! Праздничный вход: с 20 декабря по 14 января первые строки терминала складываются из снежинок.
//! Один раз за запуск приложения. Буквы рисует терминал, здесь только прикрытые места и снег поверх,
//! поэтому после последней снежинки ничего не остаётся: ни кадров, ни памяти.
//! В те же дни снег несколько секунд падает на открытой странице настроек, там же его выключают.
use crate::{
    config::ColorPalette,
    renderer::{resolve_cell_colors, rgb_u32},
    session::Session,
};
use gpui::{canvas, fill, point, prelude::*, px, size, AnyElement, App, Bounds, Hsla, Pixels, ShapedLine, SharedString, TextAlign, TextRun, Window};
use std::{
    cell::Cell,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant},
};

/// Сколько первых строк рисует снег.
const ROWS: usize = 24;
/// Следующая строка начинается позже предыдущей, буквы в строке — слева направо и немного вразнобой.
const ROW: f32 = 0.03;
const COLUMN: f32 = 0.005;
const SCATTER: f32 = 0.22;
/// Первые снежинки уже в пути, иначе вход начинался бы с пустого экрана.
const AHEAD: f32 = 0.12;
/// Полёт снежинки и проявление буквы на её месте.
const FLIGHT: f32 = 0.42;
const MELT: f32 = 0.16;
/// Строки, которых нет дольше, уже не вход, а работа.
const WAIT: Duration = Duration::from_secs(4);

#[derive(Default)]
pub struct Snow {
    /// Когда появилась каждая из первых строк.
    rows: Vec<Option<Instant>>,
    first: Option<Instant>,
}

fn season(month: i32, day: i32) -> bool {
    matches!((month, day), (12, 20..) | (1, ..=14))
}

/// Число от 0 до 1, своё у каждой клетки.
fn noise(row: usize, col: usize, salt: u32) -> f32 {
    let mut n = (row as u32).wrapping_mul(0x9e37_79b1) ^ (col as u32).wrapping_mul(0x85eb_ca77) ^ salt.wrapping_mul(0xc2b2_ae3d);
    n = (n ^ (n >> 15)).wrapping_mul(0x2c1b_3c6d);
    n = (n ^ (n >> 12)).wrapping_mul(0x297a_2d39);
    ((n ^ (n >> 15)) & 0xffff) as f32 / 65535.0
}

// В тестах дату не спрашиваем, иначе кадры зависели бы от дня запуска.
#[cfg(test)]
thread_local!(pub static HOLIDAY: Cell<bool> = const { Cell::new(false) });

/// Сейчас праздники?
pub fn holiday() -> bool {
    #[cfg(test)]
    return HOLIDAY.get();
    #[cfg(not(test))]
    // SAFETY: структура заполняется целиком, если ответ не пустой.
    unsafe {
        let (now, mut t) = (libc::time(std::ptr::null_mut()), std::mem::zeroed::<libc::tm>());
        !libc::localtime_r(&now, &mut t).is_null() && season(t.tm_mon + 1, t.tm_mday)
    }
}

/// Снег для первого сеанса, если сейчас праздники.
pub fn first(on: bool) -> Option<Snow> {
    static SEEN: AtomicBool = AtomicBool::new(false);
    (!SEEN.swap(true, Relaxed) && on && !cfg!(test) && holiday()).then(Snow::default)
}

/// Снежинок на странице, и за сколько секунд они все начинают падать.
const FLAKES: usize = 54;
const FALL: f32 = 7.0;
thread_local!(static PAGE: Cell<Option<Instant>> = const { Cell::new(None) });

/// Страницу закрыли или снег выключили: в следующий раз он пойдёт сначала.
pub fn stop() {
    PAGE.set(None);
}

/// Снег поверх страницы. Касаний не берёт, а после последней снежинки не просит кадров.
pub fn over_page(dark: bool) -> AnyElement {
    let since = PAGE.get().unwrap_or_else(Instant::now);
    PAGE.set(Some(since));
    let ink = rgb_u32(if dark { 0xdcecff } else { 0x4a86e8 });
    canvas(|_, _, _| (), move |area, (), window, cx| {
        let t = since.elapsed().as_secs_f32();
        let (w, h) = (area.size.width.as_f32(), area.size.height.as_f32());
        let font = window.text_style().font();
        let mut flying = false;
        for i in 0..FLAKES {
            let n = |salt| noise(i, 0, salt);
            // Ближние снежинки крупнее, ярче и падают быстрее.
            let near = n(1);
            let age = t - i as f32 / FLAKES as f32 * FALL;
            let y = age * (90.0 + near * 110.0) - 24.0;
            flying |= y < h;
            if age < 0.0 || y >= h {
                continue;
            }
            let x = n(2) * w + (age * (0.8 + n(3)) + n(4) * 6.3).sin() * (6.0 + near * 12.0);
            // У нижнего края снежинка тает.
            let ink = ink.opacity((0.3 + near * 0.45) * ((h - y) / 90.0).min(1.0));
            let at = area.origin + point(px(x), px(y));
            if near > 0.45 {
                // «❄» берётся из цветных смайлов и закрывает буквы.
                let text = ["❅", "❆"][i % 2];
                let run = TextRun { len: text.len(), font: font.clone(), color: ink, background_color: None, underline: None, strikethrough: None };
                let high = px(10.0 + near * 12.0);
                let flake = window.text_system().shape_line(text.into(), high, &[run], None);
                let _ = flake.paint(at, high * 1.2, TextAlign::Left, None, window, cx);
            } else {
                let d = px(2.0 + near * 5.0);
                window.paint_quad(fill(Bounds::new(at, size(d, d)), ink).corner_radii(d / 2.0));
            }
        }
        if flying {
            window.request_animation_frame();
        }
    })
    .absolute()
    .inset_0()
    .into_any_element()
}

/// Кадр поверх нарисованного терминала. `false` — снег кончился, больше он не нужен.
#[allow(clippy::too_many_arguments)]
pub fn paint(snow: &mut Snow, session: &mut Session, origin: gpui::Point<Pixels>, cell: (f32, f32), palette: &ColorPalette, font: &SharedString, window: &mut Window, cx: &mut App) -> bool {
    let now = Instant::now();
    let (off, history) = session.scrollback_metrics();
    let screen = session.parser.screen();
    if screen.alternate_screen() || snow.first.is_some_and(|t| now - t > WAIT) {
        return false;
    }
    let (rows, cols) = screen.size();
    let (cw, ch) = cell;
    let top = history - off;
    let bright = |c: u32| (c >> 16 & 255) + (c >> 8 & 255) + (c & 255) > 384;
    let ink: Hsla = rgb_u32(if bright(palette.bg) { 0x4a86e8 } else { 0xdcecff });
    let flakes: Vec<ShapedLine> = [("❄", 1.0), ("❅", 0.8), ("❆", 1.15)]
        .map(|(text, k)| {
            let run = TextRun { len: text.len(), font: gpui::font(font.clone()), color: ink, background_color: None, underline: None, strikethrough: None };
            window.text_system().shape_line(text.into(), px(ch * 0.8 * k), &[run], None)
        })
        .into();
    snow.rows.resize(ROWS, None);
    let mut flying = false;
    for r in 0..rows {
        let line = top + usize::from(r);
        if line >= ROWS {
            break;
        }
        let filled = |c: u16| screen.cell(r, c).filter(|c| !c.is_wide_continuation() && !c.contents().trim().is_empty());
        if !(0..cols).any(|c| filled(c).is_some()) {
            // Экран очистили перед приветствием: строка начнётся заново.
            snow.rows[line] = None;
            continue;
        }
        if snow.rows[line].is_none() {
            let after = snow.rows[..line].iter().flatten().max().map(|t| *t + Duration::from_secs_f32(ROW));
            snow.rows[line] = Some(after.map_or(now, |t| t.max(now)));
            snow.first.get_or_insert(now);
        }
        // Строка могла получить время чуть впереди: она ждёт очереди.
        let Some(born) = snow.rows[line] else { continue };
        let age = now.saturating_duration_since(born).as_secs_f32();
        let late = born.saturating_duration_since(now).as_secs_f32();
        if age > f32::from(cols) * COLUMN + SCATTER + FLIGHT + MELT {
            continue;
        }
        let y = origin.y.as_f32() + f32::from(r) * ch;
        for c in 0..cols {
            let Some(cell) = filled(c) else { continue };
            let t = AHEAD + age - late - f32::from(c) * COLUMN - noise(line, c.into(), 1) * SCATTER;
            let melt = ((t - FLIGHT) / MELT).clamp(0.0, 1.0);
            if melt >= 1.0 {
                continue;
            }
            flying = true;
            let x = origin.x.as_f32() + f32::from(c) * cw;
            let wide = if cell.is_wide() { cw * 2.0 } else { cw };
            // Широкие знаки вроде стрелки вылезают из своей клетки на пустую соседнюю.
            let spill = if filled(c + 1).is_none() { cw * 0.6 } else { 0.25 };
            let (_, back) = resolve_cell_colors(cell, palette, false, false);
            window.paint_quad(fill(Bounds::new(point(px(x), px(y)), size(px(wide + spill), px(ch + 0.25))), rgb_u32(back).opacity(1.0 - melt)));
            let way = (t / FLIGHT).clamp(0.0, 1.0);
            if t < 0.0 || melt > 0.5 {
                continue;
            }
            // Снежинка падает с замедлением и покачивается, на место приходит точно.
            let left = (1.0 - way).powi(2);
            let sway = (way * 7.0 + noise(line, c.into(), 2) * 6.3).sin() * 9.0 * left;
            let x = x + wide / 2.0 + sway + (noise(line, c.into(), 3) - 0.5) * 60.0 * left;
            let y = y + ch / 2.0 - (50.0 + noise(line, c.into(), 4) * 110.0) * left;
            let kind = noise(line, c.into(), 5);
            if kind < 0.35 {
                let flake = &flakes[(kind * 8.5) as usize % flakes.len()];
                let _ = flake.paint(point(px(x) - flake.width() / 2., px(y - ch / 2.0)), px(ch), TextAlign::Left, None, window, cx);
            } else {
                let d = 1.6 + kind * 1.8;
                window.paint_quad(fill(Bounds::new(point(px(x - d / 2.0), px(y - d / 2.0)), size(px(d), px(d))), ink.opacity(0.9 - melt)).corner_radii(px(d / 2.0)));
            }
        }
    }
    if flying {
        window.request_animation_frame();
    }
    // Все строки сложены, а новых пока нет: ждём их до `WAIT`, кадров это не просит.
    snow.rows.iter().any(Option::is_none) || flying
}

#[test]
fn snow_falls_only_on_holidays() {
    for (date, on) in [((12, 19), false), ((12, 20), true), ((12, 31), true), ((1, 1), true), ((1, 14), true), ((1, 15), false), ((7, 1), false)] {
        assert_eq!(season(date.0, date.1), on, "{date:?}");
    }
    let all: Vec<f32> = (0..500).map(|i| noise(i / 40, i % 40, 1)).collect();
    assert!(all.iter().all(|n| (0.0..=1.0).contains(n)));
    let middle = all.iter().sum::<f32>() / all.len() as f32;
    assert!((0.4..0.6).contains(&middle), "{middle}");
}

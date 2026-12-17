//! Дешёвая карточка: скруглённая рамка с фоном рисуется плоскими кусками.
//!
//! Шейдер скруглённого прямоугольника с границей стоит дорого на каждый пиксель большой карточки
//! (на Mali-G57 около 8–10 мс за полноэкранный слой). Здесь середина и стороны — обычные плоские
//! прямоугольники (быстрый путь шейдера), а сложный шейдер работает только на четырёх маленьких углах.

use gpui::*;

/// Цвет `above` поверх `below` (как `over` в шейдере).
fn over(below: Rgba, above: Rgba) -> Rgba {
    let a = above.a + below.a * (1.0 - above.a);
    if a <= 0.0 {
        return Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    }
    Rgba {
        r: (above.r * above.a + below.r * below.a * (1.0 - above.a)) / a,
        g: (above.g * above.a + below.g * below.a * (1.0 - above.a)) / a,
        b: (above.b * above.a + below.b * below.a * (1.0 - above.a)) / a,
        a,
    }
}

/// Слой оформления карточки: кладётся первым дочерним элементом контейнера с `relative()`.
pub fn decor(bg: Hsla, line: Hsla, radius: f32, border: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| paint_card(window, bounds, bg, line, radius, border),
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn enabled() -> bool {
    use std::sync::OnceLock;
    static V: OnceLock<bool> = OnceLock::new();
    // Для сравнения «до/после»: в ~/.termux/gpui-gfx.conf строка fastcard=0 включает обычное рисование.
    *V.get_or_init(|| crate::prof::conf("fastcard").as_deref() != Some("0"))
}

fn paint_card(window: &mut Window, b: Bounds<Pixels>, bg: Hsla, line: Hsla, radius: f32, border: f32) {
    let (x, y, w, h) = (b.origin.x, b.origin.y, b.size.width, b.size.height);
    let r = px(radius);
    let bw = px(border);
    // Слишком узкие карточки рисуем обычным способом. Полупрозрачный фон допустим: куски не перекрываются,
    // а цвет рамки считается как `over(фон, рамка)`, как в шейдере.
    if !enabled() || w < r * 2.0 + px(2.0) || h < r * 2.0 + px(2.0) || border >= radius {
        window.paint_quad(quad(b, r, bg, bw, line, BorderStyle::Solid));
        return;
    }
    let edge: Hsla = over(bg.to_rgb(), line.to_rgb()).into();
    let rect = |x: Pixels, y: Pixels, w: Pixels, h: Pixels| Bounds {
        origin: point(x, y),
        size: size(w, h),
    };
    // Стороны рамки (цвет границы поверх фона).
    window.paint_quad(fill(rect(x + r, y, w - r * 2.0, bw), edge));
    window.paint_quad(fill(rect(x + r, y + h - bw, w - r * 2.0, bw), edge));
    window.paint_quad(fill(rect(x, y + r, bw, h - r * 2.0), edge));
    window.paint_quad(fill(rect(x + w - bw, y + r, bw, h - r * 2.0), edge));
    // Фон: средняя полоса и две полосы между углами.
    window.paint_quad(fill(rect(x + bw, y + r, w - bw * 2.0, h - r * 2.0), bg));
    window.paint_quad(fill(rect(x + r, y + bw, w - r * 2.0, r - bw), bg));
    window.paint_quad(fill(rect(x + r, y + h - r, w - r * 2.0, r - bw), bg));
    // Углы: маленький скруглённый прямоугольник 2r×2r, обрезанный до своего угла.
    let corners = [
        (x, y, x, y),
        (x + w - r * 2.0, y, x + w - r, y),
        (x, y + h - r * 2.0, x, y + h - r),
        (x + w - r * 2.0, y + h - r * 2.0, x + w - r, y + h - r),
    ];
    for (cx, cy, mx, my) in corners {
        window.with_content_mask(Some(ContentMask { bounds: rect(mx, my, r, r) }), |window| {
            window.paint_quad(quad(rect(cx, cy, r * 2.0, r * 2.0), r, bg, bw, line, BorderStyle::Solid));
        });
    }
}

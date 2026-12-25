//! Радиальное меню макросов: «тап, тап, тап-и-удержание» открывает кольцо кнопок вокруг пальца
//! (`RadialMenu`/`RadialGesture` форка): ведите к кнопке и отпустите, центр — отмена.

use crate::i18n::tr;
use std::time::{Duration, Instant};

use gpui::{div, px, AnyElement, FontWeight, IntoElement, ParentElement, Styled};

use crate::theme::{argb, ThemePalette};

const RING_R: f32 = 96.0;
const BUBBLE_R: f32 = 34.0;
const DEAD_R: f32 = 36.0;
const MOVE_SLOP: f32 = 14.0;
pub const MAX_ITEMS: usize = 8;

pub const HOLD: Duration = Duration::from_millis(300);
const TAP: Duration = Duration::from_millis(250);
const GAP: Duration = Duration::from_millis(300);
const SLOP: f32 = 36.;

/// GPUI emits a mouse click only *after* a tap ends. Count completed taps,
/// then capture the third touch before the selection handles see it.
#[derive(Default)]
pub struct Gesture {
    taps: u8,
    last_up: Option<Instant>,
    down: Option<Instant>,
    origin: (f32, f32),
    pub holding: Option<Instant>,
    pub open: bool,
}

impl Gesture {
    pub fn begin(&mut self, now: Instant, x: f32, y: f32) -> bool {
        let nearby = (x - self.origin.0).hypot(y - self.origin.1) <= SLOP;
        if !nearby || !self.last_up.is_some_and(|up| now.duration_since(up) <= GAP) {
            self.taps = 0;
        }
        self.origin = (x, y);
        self.last_up = None;
        self.open = false;
        if self.taps == 2 {
            self.taps = 0;
            self.holding = Some(now);
            true
        } else {
            self.holding = None;
            self.down = Some(now);
            false
        }
    }

    pub fn tapped(&mut self, now: Instant) {
        if self
            .down
            .take()
            .is_some_and(|start| now.duration_since(start) <= TAP)
        {
            self.last_up = Some(now);
            self.taps += 1;
        }
    }

    pub fn activate(&mut self, start: Instant) -> bool {
        if self.holding != Some(start) || self.open {
            return false;
        }
        self.open = true;
        true
    }

    pub fn quick(&self) -> bool {
        self.holding.is_some_and(|start| start.elapsed() <= TAP)
    }

    pub fn too_far(&self, dx: f32, dy: f32) -> bool {
        !self.open && dx.hypot(dy) > SLOP
    }
}

pub struct RadialState {
    pub cx: f32,
    pub cy: f32,
    fx: f32,
    fy: f32,
    sx: f32,
    sy: f32,
    pub sel: Option<usize>,
    moved: bool,
    labels: Vec<String>,
}

/// Номер кнопки по смещению от центра: `0` сверху, по часовой стрелке; `None` в центре.
pub fn pick_index(dx: f32, dy: f32, n: usize) -> Option<usize> {
    if n == 0 || dx.hypot(dy) < DEAD_R {
        return None;
    }
    let ang = dy.atan2(dx).to_degrees() + 90.0;
    let step = 360.0 / n as f32;
    Some((((ang % 360.0 + 360.0) % 360.0) / step).round() as usize % n)
}

impl RadialState {
    /// `None`, если макросов нет.
    pub fn new(x: f32, y: f32, labels: &[String], screen: (f32, f32)) -> Option<Self> {
        if labels.is_empty() {
            return None;
        }
        let reach = RING_R + BUBBLE_R + 10.0;
        let cx = x.max(reach).min((screen.0 - reach).max(reach));
        let cy = y.max(reach + 40.0).min((screen.1 - reach).max(reach + 40.0));
        Some(Self {
            cx,
            cy,
            fx: x,
            fy: y,
            sx: x,
            sy: y,
            sel: None,
            moved: false,
            labels: labels.iter().take(MAX_ITEMS).cloned().collect(),
        })
    }

    /// Возвращает `true`, если выбранная кнопка изменилась.
    pub fn move_to(&mut self, x: f32, y: f32) -> bool {
        self.fx = x;
        self.fy = y;
        if !self.moved && (x - self.sx).hypot(y - self.sy) > MOVE_SLOP {
            self.moved = true;
        }
        let n = if self.moved {
            pick_index(x - self.cx, y - self.cy, self.labels.len())
        } else {
            None
        };
        let changed = n != self.sel;
        self.sel = n;
        changed
    }
}

fn short(label: &str) -> String {
    if label.chars().count() > 9 {
        let mut s: String = label.chars().take(8).collect();
        s.push('…');
        s
    } else {
        label.to_string()
    }
}

pub fn render_radial(r: &RadialState, theme: &ThemePalette) -> AnyElement {
    let _p = crate::prof::scope("ui.radial");
    let n = r.labels.len();
    let disc_r = RING_R + BUBBLE_R + 6.0;
    let disc_bg = if theme.is_dark { argb(0xB31A1C21) } else { argb(0xB3FFFFFF) };
    let mut root = div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .bg(argb(0x33000000))
        .child(
            div()
                .absolute()
                .left(px(r.cx - disc_r))
                .top(px(r.cy - disc_r))
                .w(px(disc_r * 2.0))
                .h(px(disc_r * 2.0))
                .rounded_full()
                .bg(disc_bg),
        )
        .child(
            div()
                .absolute()
                .left(px(r.cx - DEAD_R))
                .top(px(r.cy - DEAD_R))
                .w(px(DEAD_R * 2.0))
                .h(px(DEAD_R * 2.0))
                .rounded_full()
                .border_1()
                .border_color(theme.accent.opacity(0.4)),
        );
    for (i, label) in r.labels.iter().enumerate() {
        let a = (-90.0 + i as f32 * 360.0 / n as f32).to_radians();
        let (bx, by) = (r.cx + RING_R * a.cos(), r.cy + RING_R * a.sin());
        let on = r.sel == Some(i);
        let br = if on { BUBBLE_R * 1.12 } else { BUBBLE_R };
        root = root.child(
            div()
                .absolute()
                .left(px(bx - br))
                .top(px(by - br))
                .w(px(br * 2.0))
                .h(px(br * 2.0))
                .rounded_full()
                .bg(if on { theme.accent } else { theme.surface2 })
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.0))
                .font_weight(FontWeight::BOLD)
                .text_color(if on { theme.on_accent } else { theme.text })
                .child(short(label)),
        );
    }
    root = root.child(
        div()
            .absolute()
            .left(px(r.fx.clamp(0.0, 4000.0) - 9.0))
            .top(px(r.fy.clamp(0.0, 4000.0) - 9.0))
            .w(px(18.0))
            .h(px(18.0))
            .rounded_full()
            .bg(theme.accent.opacity(0.6)),
    );
    let tip = match r.sel {
        Some(i) => trf!("{}  —  отпустите", "{}  —  release", r.labels[i]),
        None => tr("Ведите к кнопке  ·  в центре отмена", "Move to a button  ·  centre cancels").to_string(),
    };
    let tip_w = 28.0 + tip.chars().count() as f32 * 7.2;
    root.child(
        div()
            .absolute()
            .left(px(r.cx - tip_w / 2.0))
            .top(px(r.cy - RING_R - BUBBLE_R - 64.0))
            .w(px(tip_w))
            .h(px(34.0))
            .rounded_full()
            .bg(if r.sel.is_some() { theme.accent } else { theme.surface2 })
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(14.0))
            .text_color(if r.sel.is_some() { theme.on_accent } else { theme.text })
            .child(tip),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_requires_two_quick_nearby_taps_and_ignores_stale_timers() {
        let mut g = Gesture::default();
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        for (ms, x) in [(0, 0.), (400, 0.), (500, 0.), (600, 80.), (670, 80.)] {
            assert!(!g.begin(at(ms), x, 0.));
            g.tapped(at(ms + 40));
        }
        assert!(g.begin(at(760), 80., 0.));
        assert!(g.too_far(37., 0.));
        assert!(!g.activate(at(600)));
        assert!(g.activate(at(760)));
        assert!(!g.activate(at(760)));
        assert!(!g.too_far(100., 0.));
        assert!(!g.begin(at(1200), 80., 0.));
        g.tapped(at(1451));
        assert!(!g.begin(at(1500), 80., 0.));
        g.tapped(at(1550));
        assert!(!g.begin(at(1600), 80., 0.));
    }

    #[::core::prelude::v1::test]
    fn pick_goes_clockwise_from_top_and_centre_cancels() {
        assert_eq!(pick_index(0.0, -90.0, 8), Some(0));
        assert_eq!(pick_index(90.0, 0.0, 8), Some(2));
        assert_eq!(pick_index(0.0, 90.0, 8), Some(4));
        assert_eq!(pick_index(-90.0, 0.0, 8), Some(6));
        assert_eq!(pick_index(10.0, 10.0, 8), None);
        assert_eq!(pick_index(0.0, -90.0, 0), None);
    }

    #[::core::prelude::v1::test]
    fn needs_slop_before_selecting_and_reports_changes() {
        let labels: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let mut r = RadialState::new(500.0, 800.0, &labels, (1000.0, 2000.0)).unwrap();
        assert!(!r.move_to(505.0, 800.0));
        assert_eq!(r.sel, None);
        assert!(r.move_to(r.cx + 90.0, r.cy));
        assert_eq!(r.sel, Some(1));
        assert!(!r.move_to(r.cx + 91.0, r.cy));
        assert!(RadialState::new(0.0, 0.0, &[], (100.0, 100.0)).is_none());
    }
}

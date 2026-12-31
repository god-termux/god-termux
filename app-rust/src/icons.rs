//! Векторные иконки интерфейса, отрисованные через GPUI `PathBuilder`.

use gpui::{
    canvas, point, px, Bounds, FillOptions, FillRule, Hsla, IntoElement, PathBuilder, PathStyle,
    Pixels, Styled as _,
};

/// Вспомогательный рисовальщик для точного переноса SVG-путей в `24x24` viewport.
struct SvgPen<'a> {
    builder: &'a mut PathBuilder,
    ox: f32,
    oy: f32,
    scale: f32,
    cx: f32,
    cy: f32,
    last_cp2: Option<(f32, f32)>,
}

impl<'a> SvgPen<'a> {
    fn new(builder: &'a mut PathBuilder, bounds: Bounds<Pixels>) -> Option<Self> {
        let bw = bounds.size.width.as_f32();
        let bh = bounds.size.height.as_f32();
        let min_side = bw.min(bh);
        if min_side <= 0.5 {
            return None;
        }
        let scale = min_side / 24.0;
        let ox = bounds.origin.x.as_f32() + (bw - 24.0 * scale) * 0.5;
        let oy = bounds.origin.y.as_f32() + (bh - 24.0 * scale) * 0.5;
        Some(Self {
            builder,
            ox,
            oy,
            scale,
            cx: 0.0,
            cy: 0.0,
            last_cp2: None,
        })
    }

    #[inline]
    fn pt(&self, x: f32, y: f32) -> gpui::Point<Pixels> {
        point(px(self.ox + x * self.scale), px(self.oy + y * self.scale))
    }

    fn m_abs(&mut self, x: f32, y: f32) {
        self.cx = x;
        self.cy = y;
        self.last_cp2 = None;
        self.builder.move_to(self.pt(x, y));
    }

    fn l_abs(&mut self, x: f32, y: f32) {
        self.cx = x;
        self.cy = y;
        self.last_cp2 = None;
        self.builder.line_to(self.pt(x, y));
    }

    fn l_rel(&mut self, dx: f32, dy: f32) {
        self.l_abs(self.cx + dx, self.cy + dy);
    }

    fn h_rel(&mut self, dx: f32) {
        self.l_abs(self.cx + dx, self.cy);
    }

    fn c_abs(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.builder
            .cubic_bezier_to(self.pt(x, y), self.pt(x1, y1), self.pt(x2, y2));
        self.last_cp2 = Some((x2, y2));
        self.cx = x;
        self.cy = y;
    }

    fn c_rel(&mut self, dx1: f32, dy1: f32, dx2: f32, dy2: f32, dx: f32, dy: f32) {
        self.c_abs(
            self.cx + dx1,
            self.cy + dy1,
            self.cx + dx2,
            self.cy + dy2,
            self.cx + dx,
            self.cy + dy,
        );
    }

    fn s_abs(&mut self, x2: f32, y2: f32, x: f32, y: f32) {
        let (x1, y1) = match self.last_cp2 {
            Some((px2, py2)) => (2.0 * self.cx - px2, 2.0 * self.cy - py2),
            None => (self.cx, self.cy),
        };
        self.c_abs(x1, y1, x2, y2, x, y);
    }

    fn s_rel(&mut self, dx2: f32, dy2: f32, dx: f32, dy: f32) {
        self.s_abs(self.cx + dx2, self.cy + dy2, self.cx + dx, self.cy + dy);
    }

    fn close(&mut self) {
        self.last_cp2 = None;
        self.builder.close();
    }
}

/// Иконка шестерёнки из оригинального `ic_settings.xml` (24x24 viewport) с вырезанным центром.
pub fn icon_settings(size_px: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut builder = PathBuilder::fill().with_style(PathStyle::Fill(
                FillOptions::default().with_fill_rule(FillRule::EvenOdd),
            ));
            let Some(mut pen) = SvgPen::new(&mut builder, bounds) else {
                return;
            };

            // Внешний контур 8 зубцов (ic_settings.xml).
            pen.m_abs(19.14, 12.94);
            pen.c_rel(0.04, -0.3, 0.06, -0.61, 0.06, -0.94);
            pen.c_rel(0.0, -0.32, -0.02, -0.64, -0.07, -0.94);
            pen.l_rel(2.03, -1.58);
            pen.c_rel(0.18, -0.14, 0.23, -0.41, 0.12, -0.61);
            pen.l_rel(-1.92, -3.32);
            pen.c_rel(-0.12, -0.22, -0.37, -0.29, -0.59, -0.22);
            pen.l_rel(-2.39, 0.96);
            pen.c_rel(-0.5, -0.38, -1.03, -0.7, -1.62, -0.94);
            pen.l_abs(14.4, 2.81);
            pen.c_rel(-0.04, -0.24, -0.24, -0.41, -0.48, -0.41);
            pen.h_rel(-3.84);
            pen.c_rel(-0.24, 0.0, -0.43, 0.17, -0.47, 0.41);
            pen.l_abs(9.25, 5.35);
            pen.c_abs(8.66, 5.59, 8.12, 5.92, 7.63, 6.29);
            pen.l_abs(5.24, 5.33);
            pen.c_rel(-0.22, -0.08, -0.47, 0.0, -0.59, 0.22);
            pen.l_abs(2.74, 8.87);
            pen.c_abs(2.62, 9.08, 2.66, 9.34, 2.86, 9.48);
            pen.l_rel(2.03, 1.58);
            pen.c_abs(4.84, 11.36, 4.8, 11.69, 4.8, 12.0);
            pen.s_rel(0.02, 0.64, 0.07, 0.94);
            pen.l_rel(-2.03, 1.58);
            pen.c_rel(-0.18, 0.14, -0.23, 0.41, -0.12, 0.61);
            pen.l_rel(1.92, 3.32);
            pen.c_rel(0.12, 0.22, 0.37, 0.29, 0.59, 0.22);
            pen.l_rel(2.39, -0.96);
            pen.c_rel(0.5, 0.38, 1.03, 0.7, 1.62, 0.94);
            pen.l_rel(0.36, 2.54);
            pen.c_rel(0.05, 0.24, 0.24, 0.41, 0.48, 0.41);
            pen.h_rel(3.84);
            pen.c_rel(0.24, 0.0, 0.44, -0.17, 0.47, -0.41);
            pen.l_rel(0.36, -2.54);
            pen.c_rel(0.59, -0.24, 1.13, -0.56, 1.62, -0.94);
            pen.l_rel(2.39, 0.96);
            pen.c_rel(0.22, 0.08, 0.47, 0.0, 0.59, -0.22);
            pen.l_rel(1.92, -3.32);
            pen.c_rel(0.12, -0.22, 0.07, -0.47, -0.12, -0.61);
            pen.l_abs(19.14, 12.94);
            pen.close();

            // Внутреннее отверстие радиуса 3.6.
            pen.m_abs(12.0, 15.6);
            pen.c_rel(-1.98, 0.0, -3.6, -1.62, -3.6, -3.6);
            pen.s_rel(1.62, -3.6, 3.6, -3.6);
            pen.s_rel(3.6, 1.62, 3.6, 3.6);
            pen.s_abs(13.98, 15.6, 12.0, 15.6);
            pen.close();

            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
}

/// Шеврон вправо (`M9,5 L16,12 L9,19`) из `god_ic_chevron.xml`.
pub fn icon_chevron_right(size_px: f32, stroke_px: f32, color: Hsla) -> impl IntoElement {
    chevron(size_px, stroke_px, color, [(9., 5.), (16., 12.), (9., 19.)])
}

/// Шеврон влево (`M15,5 L8,12 L15,19`) из `god_ic_chevron_left.xml`.
pub fn icon_chevron_left(size_px: f32, stroke_px: f32, color: Hsla) -> impl IntoElement {
    chevron(size_px, stroke_px, color, [(15., 5.), (8., 12.), (15., 19.)])
}

pub fn icon_chevron_down(size_px: f32, color: Hsla) -> impl IntoElement {
    chevron(size_px, 1.3, color, [(5., 9.), (12., 16.), (19., 9.)])
}

fn chevron(size_px: f32, stroke_px: f32, color: Hsla, points: [(f32, f32); 3]) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut builder = PathBuilder::stroke(px(stroke_px.max(0.5)));
            let Some(mut pen) = SvgPen::new(&mut builder, bounds) else {
                return;
            };
            let [a, b, c] = points;
            pen.m_abs(a.0, a.1);
            pen.l_abs(b.0, b.1);
            pen.l_abs(c.0, c.1);
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
}

/// Иконка разделения экрана (`god_ic_split.xml`: две панели рядом).
pub fn icon_split(size_px: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut builder = PathBuilder::stroke(px(1.6));
            let Some(mut pen) = SvgPen::new(&mut builder, bounds) else {
                return;
            };
            // Левая панель: x=3.75..9.75, y=4.75..19.25
            pen.m_abs(3.75, 4.75);
            pen.l_abs(9.75, 4.75);
            pen.l_abs(9.75, 19.25);
            pen.l_abs(3.75, 19.25);
            pen.close();
            // Правая панель: x=14.25..20.25, y=4.75..19.25
            pen.m_abs(14.25, 4.75);
            pen.l_abs(20.25, 4.75);
            pen.l_abs(20.25, 19.25);
            pen.l_abs(14.25, 19.25);
            pen.close();
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
}

/// Иконка захвата панели в мини-шапке (3 горизонтальные полоски, `PaneView.IconButton.GRIP`).
pub fn icon_pane_grip(size_px: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut builder = PathBuilder::stroke(px(1.2));
            let Some(mut pen) = SvgPen::new(&mut builder, bounds) else {
                return;
            };
            for y in [7.5, 12.0, 16.5] {
                pen.m_abs(6.0, y);
                pen.l_abs(18.0, y);
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
}

/// Иконка «разделить вправо» в мини-шапке (`PaneView.IconButton.SPLIT_RIGHT`).
pub fn icon_pane_split_right(size_px: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut builder = PathBuilder::stroke(px(1.2));
            let Some(mut pen) = SvgPen::new(&mut builder, bounds) else {
                return;
            };
            pen.m_abs(5.0, 5.0);
            pen.l_abs(19.0, 5.0);
            pen.l_abs(19.0, 19.0);
            pen.l_abs(5.0, 19.0);
            pen.close();
            pen.m_abs(12.0, 5.0);
            pen.l_abs(12.0, 19.0);
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
}

/// Иконка «разделить вниз» в мини-шапке (`PaneView.IconButton.SPLIT_DOWN`).
pub fn icon_pane_split_down(size_px: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut builder = PathBuilder::stroke(px(1.2));
            let Some(mut pen) = SvgPen::new(&mut builder, bounds) else {
                return;
            };
            pen.m_abs(5.0, 5.0);
            pen.l_abs(19.0, 5.0);
            pen.l_abs(19.0, 19.0);
            pen.l_abs(5.0, 19.0);
            pen.close();
            pen.m_abs(5.0, 12.0);
            pen.l_abs(19.0, 12.0);
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
}

/// Иконка «закрыть панель» в мини-шапке (`PaneView.IconButton.CLOSE`).
pub fn icon_pane_close(size_px: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut builder = PathBuilder::stroke(px(1.3));
            let Some(mut pen) = SvgPen::new(&mut builder, bounds) else {
                return;
            };
            pen.m_abs(6.5, 6.5);
            pen.l_abs(17.5, 17.5);
            pen.m_abs(6.5, 17.5);
            pen.l_abs(17.5, 6.5);
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
}

pub fn icon_backspace(color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut builder = PathBuilder::stroke(px(1.4));
            let Some(mut pen) = SvgPen::new(&mut builder, bounds) else { return };
            pen.m_abs(2., 12.);
            pen.l_abs(8., 4.);
            pen.l_abs(22., 4.);
            pen.l_abs(22., 20.);
            pen.l_abs(8., 20.);
            pen.close();
            pen.m_abs(11., 9.);
            pen.l_abs(17., 15.);
            pen.m_abs(11., 15.);
            pen.l_abs(17., 9.);
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(17.))
    .h(px(17.))
    .flex_shrink_0()
}

/// Значки из линий: боковая панель окна и макросы.
#[derive(Clone, Copy)]
pub enum Control {
    Menu,
    Keyboard,
    Keys,
    Mouse,
    Fullscreen,
    Terminal,
    Window,
    Scale,
    Lens,
    Macro,
    Hide,
    Play,
    Stop,
    Plus,
    Minus,
    Close,
    Edit,
    Trash,
    Copy,
    Loop,
    Hold,
    Star,
    Grip,
    Enter,
    Backspace,
    Space,
    Globe,
    Back,
    Next,
    Half,
    Full,
    Grid,
    Field,
    Calc,
}

/// Shift как в HeliBoard: контур, закрашенный, с чертой снизу, когда заглавные закреплены.
pub fn icon_shift(size_px: f32, color: Hsla, filled: bool, locked: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut builder = if filled { PathBuilder::fill() } else { PathBuilder::stroke(px(1.6)) };
            let Some(mut pen) = SvgPen::new(&mut builder, bounds) else { return };
            let low = if locked { 17. } else { 20. };
            pen.m_abs(9., low);
            for (x, y) in [(9., 12.), (4.5, 12.), (12., 3.5), (19.5, 12.), (15., 12.), (15., low), (9., low), (9., low - 1.)] {
                pen.l_abs(x, y);
            }
            if locked {
                pen.m_abs(5., 20.);
                for (x, y) in [(19., 20.), (19., 22.), (5., 22.), (5., 20.)] {
                    pen.l_abs(x, y);
                }
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(size_px))
    .flex_shrink_0()
}

pub fn icon_control(icon: Control, size_px: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut builder = PathBuilder::stroke(px(1.6));
            let Some(mut pen) = SvgPen::new(&mut builder, bounds) else { return };
            let mut lines = |lines: &[&[(f32, f32)]]| {
                for line in lines {
                    pen.m_abs(line[0].0, line[0].1);
                    line[1..].iter().for_each(|p| pen.l_abs(p.0, p.1));
                }
            };
            match icon {
                Control::Menu => lines(&[&[(4., 7.), (20., 7.)], &[(4., 12.), (20., 12.)], &[(4., 17.), (20., 17.)]]),
                Control::Keyboard => lines(&[
                    &[(2., 6.), (22., 6.), (22., 18.), (2., 18.), (2., 5.2)],
                    &[(6., 10.), (8., 10.)],
                    &[(11., 10.), (13., 10.)],
                    &[(16., 10.), (18., 10.)],
                    &[(8., 14.), (16., 14.)],
                ]),
                Control::Keys => lines(&[
                    &[(3., 8.), (10., 8.), (10., 16.), (3., 16.), (3., 7.2)],
                    &[(14., 8.), (21., 8.), (21., 16.), (14., 16.), (14., 7.2)],
                ]),
                Control::Fullscreen => lines(&[
                    &[(4., 9.), (4., 4.), (9., 4.)],
                    &[(15., 4.), (20., 4.), (20., 9.)],
                    &[(20., 15.), (20., 20.), (15., 20.)],
                    &[(9., 20.), (4., 20.), (4., 15.)],
                ]),
                Control::Terminal => lines(&[&[(5., 6.), (11., 12.), (5., 18.)], &[(13., 18.), (20., 18.)]]),
                Control::Window => lines(&[
                    &[(3., 4.), (21., 4.), (21., 20.), (3., 20.), (3., 3.2)],
                    &[(3., 9.), (21., 9.)],
                ]),
                Control::Scale => lines(&[
                    &[(4., 20.), (20., 4.)],
                    &[(4., 13.), (4., 20.), (11., 20.)],
                    &[(13., 4.), (20., 4.), (20., 11.)],
                ]),
                Control::Macro => lines(&[&[(13., 3.), (5., 13.), (12., 13.), (11., 21.), (19., 11.), (12., 11.), (13., 3.)]]),
                Control::Enter => lines(&[&[(20., 7.), (20., 12.), (4., 12.)], &[(9., 7.), (4., 12.), (9., 17.)]]),
                Control::Backspace => lines(&[
                    &[(7., 4.), (23., 4.), (23., 20.), (7., 20.), (1.5, 12.), (7., 4.), (10., 4.)],
                    &[(10., 8.), (18., 16.)],
                    &[(18., 8.), (10., 16.)],
                ]),
                Control::Grid => lines(&[
                    &[(4., 4.), (10., 4.), (10., 10.), (4., 10.), (4., 3.2)],
                    &[(14., 4.), (20., 4.), (20., 10.), (14., 10.), (14., 3.2)],
                    &[(4., 14.), (10., 14.), (10., 20.), (4., 20.), (4., 13.2)],
                    &[(14., 14.), (20., 14.), (20., 20.), (14., 20.), (14., 13.2)],
                ]),
                Control::Calc => lines(&[
                    &[(5., 3.), (19., 3.), (19., 21.), (5., 21.), (5., 2.2)],
                    &[(8.5, 7.5), (15.5, 7.5)],
                    &[(8.5, 12.5), (10., 12.5)],
                    &[(14., 12.5), (15.5, 12.5)],
                    &[(8.5, 16.5), (10., 16.5)],
                    &[(14., 16.5), (15.5, 16.5)],
                ]),
                Control::Field => lines(&[&[(2., 7.), (22., 7.), (22., 17.), (2., 17.), (2., 6.2)], &[(6., 10.), (6., 14.)]]),
                Control::Space => lines(&[&[(4., 10.), (4., 15.), (20., 15.), (20., 10.)]]),
                Control::Back => lines(&[&[(15., 5.), (8., 12.), (15., 19.)]]),
                Control::Next => lines(&[&[(9., 5.), (16., 12.), (9., 19.)]]),
                Control::Globe | Control::Half | Control::Full => {
                    let mut round = |wide: f32| {
                        let k = wide * 0.5523;
                        pen.m_abs(12., 3.);
                        pen.c_abs(12. + k, 3., 12. + wide, 7.03, 12. + wide, 12.);
                        pen.c_abs(12. + wide, 16.97, 12. + k, 21., 12., 21.);
                        pen.c_abs(12. - k, 21., 12. - wide, 16.97, 12. - wide, 12.);
                        pen.c_abs(12. - wide, 7.03, 12. - k, 3., 12., 3.);
                    };
                    round(9.);
                    match icon {
                        Control::Globe => {
                            round(4.);
                            for y in [9., 15.] {
                                pen.m_abs(3.6, y);
                                pen.l_abs(20.4, y);
                            }
                        }
                        // Прозрачное — кружок наполовину, непрозрачное — целиком.
                        _ => {
                            let right = if matches!(icon, Control::Half) { 12 } else { 19 };
                            for x in 5..=right {
                                let half = (81.0 - (x as f32 - 12.0).powi(2)).sqrt() - 1.0;
                                pen.m_abs(x as f32, 12.0 - half);
                                pen.l_abs(x as f32, 12.0 + half);
                            }
                        }
                    }
                }
                Control::Hide => lines(&[&[(5., 6.), (12., 13.), (19., 6.)], &[(5., 19.), (19., 19.)]]),
                Control::Play => lines(&[&[(8., 5.), (19., 12.), (8., 19.), (8., 5.), (19., 12.)]]),
                Control::Stop => lines(&[&[(6., 6.), (18., 6.), (18., 18.), (6., 18.), (6., 5.2)]]),
                Control::Plus => lines(&[&[(12., 5.), (12., 19.)], &[(5., 12.), (19., 12.)]]),
                Control::Minus => lines(&[&[(5., 12.), (19., 12.)]]),
                Control::Close => lines(&[&[(6., 6.), (18., 18.)], &[(18., 6.), (6., 18.)]]),
                Control::Edit => lines(&[
                    &[(4., 20.), (5., 15.), (16., 4.), (20., 8.), (9., 19.), (4., 20.), (5., 15.)],
                    &[(13., 7.), (17., 11.)],
                ]),
                Control::Trash => lines(&[
                    &[(4., 7.), (20., 7.)],
                    &[(9., 7.), (9., 4.), (15., 4.), (15., 7.)],
                    &[(6., 7.), (7., 20.), (17., 20.), (18., 7.)],
                ]),
                Control::Copy => lines(&[
                    &[(8., 8.), (20., 8.), (20., 20.), (8., 20.), (8., 7.2)],
                    &[(16., 8.), (16., 4.), (4., 4.), (4., 16.), (8., 16.)],
                ]),
                Control::Loop => lines(&[
                    &[(4., 12.), (4., 7.), (19., 7.)],
                    &[(16., 4.), (19., 7.), (16., 10.)],
                    &[(20., 12.), (20., 17.), (5., 17.)],
                    &[(8., 14.), (5., 17.), (8., 20.)],
                ]),
                Control::Hold => lines(&[&[(12., 3.), (12., 14.)], &[(7., 9.), (12., 14.), (17., 9.)], &[(5., 20.), (19., 20.)]]),
                Control::Star => lines(&[&[
                    (12., 3.), (14.5, 9.1), (21., 9.6), (16., 13.8), (17.6, 20.2), (12., 16.7), (6.4, 20.2), (8., 13.8),
                    (3., 9.6), (9.5, 9.1), (12., 3.), (14.5, 9.1),
                ]]),
                Control::Grip => lines(&[&[(6., 9.), (18., 9.)], &[(6., 15.), (18., 15.)]]),
                Control::Mouse => {
                    lines(&[&[(12., 3.), (12., 10.)], &[(6., 10.), (18., 10.)]]);
                    pen.m_abs(6., 9.);
                    pen.c_abs(6., 1., 18., 1., 18., 9.);
                    pen.l_abs(18., 15.);
                    pen.c_abs(18., 23., 6., 23., 6., 15.);
                    pen.close();
                }
                Control::Lens => {
                    lines(&[&[(15., 15.), (21., 21.)]]);
                    pen.m_abs(17., 10.);
                    pen.c_abs(17., 0.7, 3., 0.7, 3., 10.);
                    pen.c_abs(3., 19.3, 17., 19.3, 17., 10.);
                    pen.close();
                }
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
}

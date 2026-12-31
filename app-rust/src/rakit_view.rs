//! Документ `rakit` в окне GPUI: кадры, плитки видеокарты и касания.
//! Им пользуются «Своя страница», полоска виджетов и страница обновления.
use gpui::*;
use rakit::{
    input::Button,
    layout::R,
    tiles::{Op, Tiles},
    ui::Ui,
    value::Rgba as Color,
};
use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const HOLD: Duration = Duration::from_millis(500);
const SLOP: f32 = 10.0;
/// Анимацию за краем экрана документ проверяет редко, а не каждый кадр.
const STILL: u32 = 10;
const NAP: Duration = Duration::from_millis(100);
/// Столько документ стоит, прежде чем убрать лишние плитки.
const REST: Duration = Duration::from_millis(900);
/// Бесконечной анимации хватает 60 кадров в секунду. Меньше 16 мс, чтобы
/// успеть к своему кадру экрана.
const CALM: Duration = Duration::from_millis(12);

/// Где живёт документ. Оба остаются в потоке рисования.
#[derive(Clone, Copy, PartialEq)]
pub enum Slot {
    Page,
    Widgets,
    News,
}

pub struct View {
    pub ui: Ui,
    pub tiles: Tiles<Arc<RenderImage>>,
    ops: Vec<Op<Arc<RenderImage>>>,
    last: Instant,
    born: Instant,
    /// Касание: начало и место, пока оно не стало протяжкой.
    pub hold: Option<(Instant, Point<Pixels>)>,
    /// Где документ стоит в окне.
    pub at: Point<Pixels>,
    /// Сколько кадров подряд анимация ничего не меняет на экране.
    still: u32,
    /// До какого времени документ ждёт таймер вместо следующего кадра.
    pub asleep: Option<(Instant, u64)>,
    naps: u64,
    /// Когда кадр менялся, ждёт ли уборка своего часа и есть ли что убирать.
    drawn: Instant,
    sweeping: bool,
    spare: bool,
}

pub fn with<T>(slot: Slot, f: impl FnOnce(&mut View) -> T) -> Option<T> {
    match slot {
        Slot::Page => crate::rakit_page::with(|s| f(s)),
        Slot::Widgets => crate::widget_view::with(|s| f(&mut s.view)),
        Slot::News => crate::news_view::with(|s| f(&mut s.view)),
    }
}

impl View {
    pub fn new(ui: Ui) -> View {
        View {
            ui,
            tiles: Tiles::default(),
            ops: vec![],
            last: Instant::now(),
            born: Instant::now(),
            hold: None,
            at: Point::default(),
            still: 0,
            asleep: None,
            naps: 0,
            drawn: Instant::now(),
            sweeping: false,
            spare: false,
        }
    }
    /// Рисунок устарел целиком, например после чтения изменённых файлов.
    pub fn redraw(&mut self) {
        self.tiles.clear();
        self.ops.clear();
    }
    /// Размер места под документ. `true`, если он новый.
    pub fn resize(&mut self, size: Size<Pixels>, k: f32) -> bool {
        let (w, h) = (size.width.as_f32(), size.height.as_f32());
        let old = self.ui.viewport();
        self.ui.set_viewport(w, h, k);
        // Клавиатура меняет только высоту, плитки от неё не зависят.
        if old.ratio != k {
            self.tiles.clear();
        }
        (old.width, old.height, old.ratio) != (w, h, k)
    }
    /// Палец держат достаточно долго. `true`, если документу это нужно.
    pub fn long_press(&mut self) -> bool {
        if self.hold.is_none_or(|h| h.0.elapsed() < HOLD) {
            return false;
        }
        self.hold = None;
        self.ui.set_pointer(1, true);
        self.ui.long_press()
    }
    /// Двигает время. После простоя оно не прыгает.
    pub fn advance(&mut self) -> bool {
        let dt = self.last.elapsed().as_secs_f32().min(0.1);
        self.last = Instant::now();
        self.ui.update(dt)
    }
    /// Готовит рисунок кадра.
    pub fn compose(&mut self, changed: bool) {
        if !changed && !self.ops.is_empty() {
            return;
        }
        let ops = self.ui.compose(&mut self.tiles, &mut image);
        let idle = ops == self.ops && self.ui.animating() && !self.ui.moving_by_hand();
        self.still = if idle { self.still + 1 } else { 0 };
        self.ops = ops;
        (self.drawn, self.spare) = (Instant::now(), true);
    }
    /// Документ постоял без кадров: плитки, которых не видно, больше не
    /// нужны. `None`, если ждать надо ещё.
    fn sweep(&mut self) -> Option<Vec<Arc<RenderImage>>> {
        if self.drawn.elapsed() < REST && !self.ui.animating() {
            return None;
        }
        self.sweeping = false;
        if self.ui.animating() {
            return Some(vec![]);
        }
        self.spare = false;
        self.tiles.trim();
        Some(self.tiles.take_gone())
    }
    /// Номер нового таймера, если он нужен. Второй рядом с первым не ставится,
    /// иначе кадры пойдут вдвое чаще. Потерянный таймер ждут недолго.
    fn sleep(&mut self, nap: Duration) -> Option<u64> {
        const LOST: Duration = Duration::from_millis(500);
        let now = Instant::now();
        if self.asleep.is_some_and(|(t, _)| now < t + LOST && t <= now + nap) {
            return None;
        }
        self.naps += 1;
        self.asleep = Some((now + nap, self.naps));
        Some(self.naps)
    }
    /// Сработал таймер. Заменённый другим ничего не делает.
    fn wake(&mut self, id: u64) -> bool {
        let mine = self.asleep.is_some_and(|a| a.1 == id);
        if mine {
            self.asleep = None;
        }
        mine
    }
}

/// Плитка в виде, который ждёт GPUI: BGRA без умножения на прозрачность.
fn image(pix: rakit::raster::Pixmap) -> Arc<RenderImage> {
    let (w, h) = (pix.width(), pix.height());
    let mut data = pix.take();
    for p in data.chunks_exact_mut(4) {
        p.swap(0, 2);
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let buffer = image::RgbaImage::from_raw(w, h, data).unwrap_or_default();
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

fn color(c: Color) -> Hsla {
    Rgba { r: c.r, g: c.g, b: c.b, a: c.a }.into()
}

fn paint(s: &mut View, at: Point<Pixels>, window: &mut Window) {
    let place = |r: &R| Bounds { origin: point(at.x + px(r.x), at.y + px(r.y)), size: size(px(r.w), px(r.h)) };
    for op in &s.ops {
        let mask = match op {
            Op::Quad { mask, .. } | Op::Tile { mask, .. } => ContentMask { bounds: place(mask) },
        };
        window.with_content_mask(Some(mask), |window| match op {
            Op::Quad { rect, radii, color: fill, borders, border, .. } => window.paint_quad(quad(
                place(rect),
                Corners { top_left: px(radii[0]), top_right: px(radii[1]), bottom_right: px(radii[2]), bottom_left: px(radii[3]) },
                color(*fill),
                Edges { top: px(borders[0]), right: px(borders[1]), bottom: px(borders[2]), left: px(borders[3]) },
                color(*border),
                BorderStyle::Solid,
            )),
            Op::Tile { rect, image, .. } => {
                let b = place(rect);
                if let Err(e) = window.paint_image(b, b, Corners::default(), image.clone(), 0, false) {
                    log::warn!("rakit: {e}");
                }
            }
        });
    }
}

/// Поле ввода получило фокус (`true`) или потеряло его.
pub type Typing = Rc<dyn Fn(bool, &mut Window, &mut App)>;

fn listen(slot: Slot, hitbox: Hitbox, at: Point<Pixels>, on: Typing, window: &mut Window) {
    let local = move |p: Point<Pixels>| ((p.x - at.x).as_f32(), (p.y - at.y).as_f32());
    let area = hitbox.clone();
    window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let held = with(slot, |s| s.ui.pointer_held(1)).unwrap_or(false);
        if ev.phase == TouchPhase::Started {
            if window.default_prevented() || !area.is_hovered(window) {
                return;
            }
            window.prevent_default();
        } else if !held {
            return;
        }
        cx.stop_propagation();
        let (x, y) = local(ev.position);
        let typing = with(slot, |s| {
            s.ui.set_pointer(1, true);
            s.ui.set_time(s.born.elapsed().as_secs_f64());
            match ev.phase {
                TouchPhase::Started => {
                    s.ui.pointer_move(x, y);
                    s.ui.pointer_button(Button::Primary, true);
                    s.hold = Some((Instant::now(), ev.position));
                    None
                }
                TouchPhase::Moved => {
                    s.ui.pointer_move(x, y);
                    let far = |p: Point<Pixels>| (p.x - ev.position.x).as_f32().hypot((p.y - ev.position.y).as_f32()) > SLOP;
                    s.hold = s.hold.filter(|h| !far(h.1));
                    None
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    let before = s.ui.focused_field().is_some();
                    let tap = s.hold.take().is_some();
                    if ev.phase == TouchPhase::Ended {
                        s.ui.pointer_move(x, y);
                        s.ui.pointer_button(Button::Primary, false);
                    } else {
                        s.ui.pointer_cancel();
                    }
                    let now = s.ui.focused_field().is_some();
                    (now != before || (now && tap)).then_some(now)
                }
            }
        })
        .flatten();
        if let Some(typing) = typing {
            on(typing, window, cx);
        }
        window.refresh();
    });
    let area = hitbox.clone();
    window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.is_hovered(window) {
            let d = ev.delta.pixel_delta(px(20.0));
            let (x, y) = local(ev.position);
            with(slot, |s| {
                s.ui.set_pointer(0, false);
                s.ui.pointer_move(x, y);
                s.ui.wheel(-d.x.as_f32(), -d.y.as_f32());
            });
            cx.stop_propagation();
            window.refresh();
        }
    });
    let mouse = move |p: Point<Pixels>, press: Option<(MouseButton, bool, usize)>, window: &mut Window| {
        let (x, y) = local(p);
        with(slot, |s| {
            s.ui.set_pointer(0, false);
            s.ui.pointer_move(x, y);
            let Some((button, down, count)) = press else { return };
            let button = match button {
                MouseButton::Left => Button::Primary,
                MouseButton::Right => Button::Secondary,
                MouseButton::Middle => Button::Middle,
                _ => return,
            };
            s.ui.pointer_clicks(button, down, count as u32);
        });
        window.refresh();
    };
    let area = hitbox.clone();
    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, _| {
        if phase == DispatchPhase::Bubble && area.is_hovered(window) {
            mouse(ev.position, Some((ev.button, true, ev.click_count)), window);
        }
    });
    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, _| {
        if phase == DispatchPhase::Bubble && with(slot, |s| s.ui.pointer_held(0)).unwrap_or(false) {
            mouse(ev.position, Some((ev.button, false, ev.click_count)), window);
        }
    });
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, _| {
        if phase == DispatchPhase::Bubble && (hitbox.is_hovered(window) || with(slot, |s| s.ui.pointer_held(0)).unwrap_or(false)) {
            mouse(ev.position, None, window);
        }
    });
}

/// Плитки занимают видеопамять, закрытому документу они не нужны.
pub fn free(slot: Slot, window: &mut Window, cx: &mut App) {
    let gone = with(slot, |s| {
        s.hold = None;
        // Отпускание пальца до закрытого документа не дойдёт.
        for n in 0..2 {
            if s.ui.pointer_held(n) {
                s.ui.set_pointer(n, n == 1);
                s.ui.pointer_cancel();
            }
        }
        if s.tiles.is_empty() {
            return vec![];
        }
        s.ops.clear();
        s.tiles.clear();
        s.tiles.take_gone()
    });
    gone.into_iter().flatten().for_each(|i| cx.drop_image(i, Some(window)));
}


/// Место документа в окне. `frame` готовит кадр и отвечает, нужен ли сразу ещё один.
pub fn surface(
    slot: Slot,
    typing: Typing,
    frame: impl FnOnce(Size<Pixels>, f32, &mut Window, &mut App) -> bool + 'static,
) -> Canvas<Hitbox> {
    canvas(
        move |bounds, window, cx| {
            let k = window.scale_factor();
            let again = frame(bounds.size, k, window, cx);
            let (gone, more, nap, sweep) = with(slot, |s| {
                let nap = if s.hold.is_some() || s.ui.moving_by_hand() {
                    None
                } else if s.still >= STILL {
                    Some(NAP)
                } else {
                    s.ui.only_endless().then_some(CALM)
                };
                let more = s.ui.animating() || s.hold.is_some();
                let sweep = !more && s.spare && !std::mem::replace(&mut s.sweeping, true);
                (s.tiles.take_gone(), more, nap, sweep)
            })
            .unwrap_or_default();
            gone.into_iter().for_each(|i| cx.drop_image(i, Some(window)));
            if sweep {
                window
                    .spawn(cx, async move |cx| loop {
                        cx.background_executor().timer(REST).await;
                        if let Some(gone) = with(slot, |s| s.sweep()).unwrap_or(Some(vec![])) {
                            let _ = cx.update(|window, cx| gone.into_iter().for_each(|i| cx.drop_image(i, Some(window))));
                            break;
                        }
                    })
                    .detach();
            }
            if again {
                window.request_animation_frame();
            }
            if let (true, None) = (more, nap) {
                window.request_animation_frame();
            } else if let (true, Some(nap)) = (more, nap) {
                if let Some(id) = with(slot, |s| s.sleep(nap)).flatten() {
                    window
                        .spawn(cx, async move |cx| {
                            cx.background_executor().timer(nap).await;
                            if with(slot, |s| s.wake(id)).unwrap_or(false) {
                                let _ = cx.update(|window, _| window.refresh());
                            }
                        })
                        .detach();
                }
            }
            window.insert_hitbox(bounds, HitboxBehavior::Normal)
        },
        move |bounds, hitbox, window, _| {
            let k = window.scale_factor();
            let fit = |v: Pixels| px((v.as_f32() * k).round() / k);
            let at = point(fit(bounds.origin.x), fit(bounds.origin.y));
            with(slot, |s| {
                s.at = at;
                paint(s, at, window);
            });
            listen(slot, hitbox, at, typing, window);
        },
    )
}

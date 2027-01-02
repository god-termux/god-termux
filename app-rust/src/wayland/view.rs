//! Показ окна программы во вкладке и всё, что нужно для управления им.
use crate::i18n::tr;
use super::{
    controls::WindowCommand,
    hand::{Hand, LONG_PRESS},
    send, unit, Button, Command, Pane,
};
use crate::{
    icons,
    renderer::{register_drawer_swipe, CanvasAction, RendererCache, TerminalPaintInput, EDGE_SWIPE_GUTTER_DP},
    theme::ThemePalette,
    ui_chrome::{CommandSink, UiCommand},
};
use gpui::{
    canvas, div, fill, point, prelude::*, px, rgb, size, App, Bounds, Corners, DispatchPhase, Hitbox, HitboxBehavior,
    Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, PinchEvent, Pixels, Point,
    ScrollDelta, ScrollEvent, SharedString, TouchDragEvent, TouchPhase, Window,
};
use smithay::backend::input::AxisSource;
use std::{
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard},
    time::Instant,
};

type OnAction = Rc<dyn Fn(CanvasAction, &mut Window, &mut App)>;

fn lock(hand: &Mutex<Hand>) -> MutexGuard<'_, Hand> {
    hand.lock().unwrap_or_else(|e| e.into_inner())
}

/// Отправляет программе то, что накопили жесты, и перерисовывает вкладку.
fn act(hand: &Mutex<Hand>, window: &mut Window, f: impl FnOnce(&mut Hand)) {
    let commands = {
        let mut hand = lock(hand);
        f(&mut hand);
        hand.commands()
    };
    commands.into_iter().for_each(send);
    window.refresh();
}

pub fn render(
    pane: Pane,
    cache: Arc<Mutex<RendererCache>>,
    input: TerminalPaintInput,
    on_action: OnAction,
) -> impl IntoElement {
    let theme = input.theme.clone();
    let (hand, zoom) = (pane.hand.clone(), lock(&pane.hand).zoom());
    div()
        .size_full()
        .relative()
        .child(picture(pane, cache, input, on_action))
        .when(zoom > 1.01, |d| {
            d.child(
                div().absolute().top(px(8.)).left_0().right_0().flex().justify_center().child(
                    div()
                        .id("window-zoom")
                        .px(px(12.))
                        .py(px(6.))
                        .rounded(px(14.))
                        .bg(theme.surface2)
                        .text_color(theme.text)
                        .text_size(px(13.))
                        .occlude()
                        .on_click(move |_, window, _| act(&hand, window, Hand::reset_zoom))
                        .child(SharedString::from(format!("×{zoom:.1}  ✕"))),
                ),
            )
        })
}

/// Что над главным рядом кнопок. Открыто что-то одно, чтобы окну оставалось место.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Panel {
    #[default]
    None,
    /// Реже нужные кнопки.
    More,
    /// Страница клавиш или макросов.
    Keys,
    Scale,
}

/// Состояние кнопок: включённые подсвечены.
pub struct Open {
    pub panel: Panel,
    pub macros: bool,
    pub keyboard: bool,
    pub full: bool,
}

/// Кнопки активного окна на всю ширину экрана. Главный ряд внизу и не двигается.
pub fn window_bar(pane: &Pane, open: Open, theme: &ThemePalette, on_cmd: &CommandSink) -> impl IntoElement {
    use icons::Control;
    let button = |label: &'static str, icon: Control, on: bool, command: WindowCommand| {
        let (color, sink) = (if on { theme.on_accent } else { theme.text }, on_cmd.clone());
        div()
            .id(label)
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(3.))
            .rounded(px(12.))
            .bg(if on { theme.accent } else { theme.surface2 })
            .active(|s| s.opacity(0.7))
            .occlude()
            .on_click(move |_, window, cx| sink(UiCommand::Window(command), window, cx))
            .child(icons::icon_control(icon, 20., color))
            .child(div().text_size(px(11.)).text_color(color).whitespace_nowrap().child(label))
    };
    let settings = pane.settings;
    let keys = open.panel == Panel::Keys && !open.macros;
    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(theme.toolbar_bg)
        .pb(px(4.))
        .when(open.panel == Panel::Scale, |d| d.child(scale_buttons(theme, on_cmd)))
        .when(settings.touchpad && settings.buttons, |d| d.child(mouse_buttons(&pane.hand, theme)))
        .when(open.panel == Panel::More, |d| {
            d.child(
                row()
                    .h(px(BUTTON))
                    .child(button(tr("Лупа", "Lens"), Control::Lens, settings.lens, WindowCommand::Lens))
                    .child(button(tr("Размер", "Size"), Control::Scale, false, WindowCommand::ScaleBar))
                    .child(button(tr("Макросы", "Macros"), Control::Macro, false, WindowCommand::Macros))
                    .child(button(tr("Экран", "Screen"), Control::Fullscreen, open.full, WindowCommand::Fullscreen))
                    .child(button(tr("Окно", "Window"), Control::Window, false, WindowCommand::Menu))
                    .child(button(tr("Скрыть", "Hide"), Control::Hide, false, WindowCommand::Bar)),
            )
        })
        .child(
            row()
                .h(px(BUTTON))
                .child(button(tr("Ввод", "Type"), Control::Keyboard, open.keyboard, WindowCommand::Keyboard))
                .child(button(tr("Клавиши", "Keys"), Control::Keys, keys, WindowCommand::Keys))
                .child(button(tr("Мышь", "Mouse"), Control::Mouse, settings.touchpad, WindowCommand::Touchpad))
                .child(button(tr("Терминал", "Terminal"), Control::Terminal, false, WindowCommand::Terminal))
                .child(button(tr("Ещё", "More"), Control::Menu, open.panel == Panel::More || settings.lens, WindowCommand::More)),
        )
}

/// Высота ряда вместе с отступом сверху.
const BUTTON: f32 = 58.0;

fn row() -> gpui::Div {
    div().w_full().h(px(42.)).flex_shrink_0().flex().flex_row().gap(px(4.)).pt(px(4.))
}

fn key(label: impl Into<SharedString>, theme: &ThemePalette) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    div()
        .id(gpui::ElementId::Name(label.clone()))
        .flex_1()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .bg(theme.surface2)
        .text_color(theme.text)
        .text_size(px(14.))
        .active(|s| s.opacity(0.7))
        .occlude()
        .child(label)
}

/// Масштаб меняется под окном, поэтому результат сразу виден.
fn scale_buttons(theme: &ThemePalette, on_cmd: &CommandSink) -> impl IntoElement {
    let key = |label: String, command: WindowCommand| {
        let sink = on_cmd.clone();
        key(label, theme).on_click(move |_, window, cx| sink(UiCommand::Window(command), window, cx))
    };
    row()
        .child(key("−".into(), WindowCommand::Scale(-1)))
        .child(key(format!("{:.0}%", super::percent()), WindowCommand::ResetScale))
        .child(key("+".into(), WindowCommand::Scale(1)))
        .child(key(tr("Готово", "Done").into(), WindowCommand::ScaleBar))
}

/// ЛКМ, СКМ, ПКМ и прокрутка под курсором тачпада.
fn mouse_buttons(hand: &Arc<Mutex<Hand>>, theme: &ThemePalette) -> impl IntoElement {
    let key = |label: &'static str, press: fn(&mut Hand)| {
        let hand = hand.clone();
        key(label, theme).on_click(move |_, window, _| act(&hand, window, press))
    };
    row()
        .child(key(tr("ЛКМ", "LMB"), |h| h.click(Button::Left, (0., 0.))))
        .child(key(tr("СКМ", "MMB"), |h| h.click(Button::Middle, (0., 0.))))
        .child(key(tr("ПКМ", "RMB"), |h| h.click(Button::Right, (0., 0.))))
        .child(key("▲", |h| h.wheel((0., 0.), (0., -60.), AxisSource::Wheel)))
        .child(key("▼", |h| h.wheel((0., 0.), (0., 60.), AxisSource::Wheel)))
}

fn picture(
    pane: Pane,
    cache: Arc<Mutex<RendererCache>>,
    input: TerminalPaintInput,
    on_action: OnAction,
) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let area = ((w / unit()) as i32, (h / unit()) as i32);
            {
                let mut sent = pane.area.lock().unwrap_or_else(|e| e.into_inner());
                if *sent != area && !input.defer_resize {
                    *sent = area;
                    send(Command::Resize(pane.id, area.0, area.1));
                }
            }
            let (place, cursor, look) = {
                let mut hand = lock(&pane.hand);
                hand.layout((w, h), pane.size, unit(), pane.settings.touchpad, pane.settings.lens);
                let place = hand.above(input.cover.filter(|_| input.focused).map(|top| (top - bounds.origin.y).as_f32().max(1.0)));
                (place, hand.cursor(), hand.look())
            };
            // Начало картинки на границе пикселя, иначе текст размывается.
            let density = window.scale_factor();
            let snap = |v: Pixels| px((v.as_f32() * density).round() / density);
            let corner = bounds.origin + point(px(place.x), px(place.y));
            let corner = point(snap(corner.x), snap(corner.y));
            window.paint_quad(fill(bounds, rgb(input.palette.bg)));
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                for layer in &pane.layers {
                    let origin = corner + point(px(layer.x * place.k), px(layer.y * place.k));
                    // При дробном масштабе размер отличается от картинки меньше чем на пиксель.
                    // Тогда берём размер картинки, чтобы не размыть её.
                    let real = layer.picture.size;
                    let side = |want: f32, real: u32| {
                        let real = real as f32 / density;
                        px(if (want - real).abs() * density <= 1.0 { real } else { want })
                    };
                    let area = size(side(layer.w * place.k, real.0), side(layer.h * place.k, real.1));
                    let at = Bounds::new(origin, area);
                    let _ = window.paint_image(at, at, Corners::default(), layer.picture.image.clone(), 0, false);
                }
                if let Some((x, y)) = cursor.filter(|_| input.focused) {
                    paint_cursor(corner + point(px(x * place.k), px(y * place.k)), window);
                }
            });
            if let Some(at) = look.filter(|_| pane.settings.lens && input.focused) {
                paint_lens(&pane, bounds, corner, place.k, at, cursor.is_some(), &input, window);
            }
            send(Command::Shown(pane.id));
            if input.modal_open || input.drawer_open {
                return;
            }
            register_drawer_swipe(window, bounds, hitbox.clone(), input.focused, cache.clone(), on_action.clone());
            register_input(&pane, &input, bounds, hitbox, window, on_action.clone());
        },
    )
    .size_full()
}

const LENS: (f32, f32) = (150.0, 110.0);
const LENS_ZOOM: f32 = 2.0;

/// Увеличенное место под пальцем. Стоит над ним, а у верхнего края — под ним.
#[allow(clippy::too_many_arguments)]
fn paint_lens(
    pane: &Pane,
    bounds: Bounds<Pixels>,
    corner: Point<Pixels>,
    k: f32,
    at: (f32, f32),
    cursor: bool,
    input: &TerminalPaintInput,
    window: &mut Window,
) {
    let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
    let side = (LENS.0.min(w), LENS.1.min(h));
    let x = (at.0 - side.0 / 2.0).clamp(0.0, w - side.0);
    let y = if at.1 > side.1 + 50.0 { at.1 - side.1 - 50.0 } else { (at.1 + 50.0).min(h - side.1) };
    let lens = Bounds::new(bounds.origin + point(px(x), px(y)), size(px(side.0), px(side.1)));
    let center = lens.origin + point(px(side.0 / 2.0), px(side.1 / 2.0));
    let from = bounds.origin + point(px(at.0), px(at.1));
    window.with_content_mask(Some(gpui::ContentMask { bounds: lens }), |window| {
        window.paint_quad(fill(lens, rgb(input.palette.bg)));
        for layer in &pane.layers {
            let origin = corner + point(px(layer.x * k), px(layer.y * k)) - from;
            let origin = center + point(origin.x * LENS_ZOOM, origin.y * LENS_ZOOM);
            let area = size(px(layer.w * k * LENS_ZOOM), px(layer.h * k * LENS_ZOOM));
            let at = Bounds::new(origin, area);
            let _ = window.paint_image(at, at, Corners::default(), layer.picture.image.clone(), 0, false);
        }
        if cursor {
            paint_cursor(center, window);
        } else {
            // Перекрестие показывает точку нажатия.
            for (dx, dy, w, h) in [(-9., -1., 18., 2.), (-1., -9., 2., 18.)] {
                let line = Bounds::new(center + point(px(dx), px(dy)), size(px(w), px(h)));
                window.paint_quad(fill(line, input.theme.accent));
            }
        }
    });
    window.paint_quad(gpui::outline(lens, input.theme.accent, gpui::BorderStyle::Solid));
}

/// Стрелка с тёмной обводкой: видна на любом фоне.
fn paint_cursor(at: Point<Pixels>, window: &mut Window) {
    const SHAPE: [(f32, f32); 7] = [(0., 0.), (0., 17.), (4., 13.2), (6.8, 19.4), (9.4, 18.2), (6.7, 12.2), (12., 12.)];
    let path = |mut builder: PathBuilder| {
        builder.move_to(at);
        SHAPE[1..].iter().for_each(|p| builder.line_to(at + point(px(p.0), px(p.1))));
        builder.close();
        builder.build().ok()
    };
    for (builder, color) in [(PathBuilder::stroke(px(2.5)), rgb(0x000000)), (PathBuilder::fill(), rgb(0xFFFFFF))] {
        if let Some(path) = path(builder) {
            window.paint_path(path, Hsla::from(color));
        }
    }
}

fn mouse_button(button: MouseButton) -> Option<Button> {
    Some(match button {
        MouseButton::Left => Button::Left,
        MouseButton::Right => Button::Right,
        MouseButton::Middle => Button::Middle,
        _ => return None,
    })
}

fn register_input(
    pane: &Pane,
    input: &TerminalPaintInput,
    bounds: Bounds<Pixels>,
    hitbox: Hitbox,
    window: &mut Window,
    on_action: OnAction,
) {
    let (pane_id, focused) = (input.pane_id, input.focused);
    let local = move |p: Point<Pixels>| ((p.x - bounds.origin.x).as_f32(), (p.y - bounds.origin.y).as_f32());

    let (hand, hit, action) = (pane.hand.clone(), hitbox.clone(), on_action.clone());
    window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        if ev.phase == TouchPhase::Started {
            let edge = bounds.origin.x <= px(32.0) && ev.position.x - bounds.origin.x <= px(EDGE_SWIPE_GUTTER_DP);
            if edge || !hit.is_hovered(window) || window.default_prevented() {
                return;
            }
            window.prevent_default();
            cx.stop_propagation();
            if !focused {
                return action(CanvasAction::FocusPane(pane_id), window, cx);
            }
            let now = Instant::now();
            act(&hand, window, |h| h.down(local(ev.position), now));
            let (hand, action) = (hand.clone(), action.clone());
            window
                .spawn(cx, async move |cx| {
                    cx.background_executor().timer(LONG_PRESS).await;
                    let _ = cx.update(|window, cx| {
                        let mut held = false;
                        act(&hand, window, |h| held = h.held(now));
                        if held {
                            action(CanvasAction::HapticLongPress, window, cx);
                        }
                    });
                })
                .detach();
            return;
        }
        if !lock(&hand).active() {
            return;
        }
        cx.stop_propagation();
        act(&hand, window, |h| match ev.phase {
            TouchPhase::Ended => h.up(Instant::now()),
            TouchPhase::Cancelled => h.cancel(),
            _ => h.moved(local(ev.position)),
        });
    });

    let (hand, hit) = (pane.hand.clone(), hitbox.clone());
    window.on_mouse_event(move |ev: &PinchEvent, phase, window, cx| {
        let started = ev.phase == TouchPhase::Started;
        if phase != DispatchPhase::Bubble || !focused || (started && !hit.is_hovered(window)) {
            return;
        }
        if !started && !lock(&hand).paired() {
            return;
        }
        cx.stop_propagation();
        let at = local(ev.position);
        act(&hand, window, |h| match ev.phase {
            TouchPhase::Started => h.two_down(at, Instant::now()),
            TouchPhase::Moved => h.two_moved(at, ev.delta),
            TouchPhase::Ended | TouchPhase::Cancelled => h.two_up(Instant::now()),
        });
    });

    // Касания у левого края, где начинается жест шторки, приходят как мышь.
    let (hand, hit, action) = (pane.hand.clone(), hitbox.clone(), on_action);
    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || window.default_prevented() || !hit.is_hovered(window) {
            return;
        }
        cx.stop_propagation();
        if !focused {
            return action(CanvasAction::FocusPane(pane_id), window, cx);
        }
        let at = local(ev.position);
        if !window.last_input_was_touch() {
            return act(&hand, window, |h| mouse_button(ev.button).into_iter().for_each(|b| h.press(b, true, at)));
        }
        act(&hand, window, |h| match ev.button {
            MouseButton::Left => h.down(at, Instant::now()),
            MouseButton::Right => h.click(Button::Right, at),
            MouseButton::Middle => h.click(Button::Middle, at),
            _ => {}
        });
    });
    let (hand, hit) = (pane.hand.clone(), hitbox.clone());
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, _| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        if !window.last_input_was_touch() {
            let mut hand = lock(&hand);
            if !hand.grabbed() && (ev.pressed_button.is_some() || !focused || !hit.is_hovered(window)) {
                return;
            }
            hand.hover(local(ev.position));
            // Кадр нужен только нарисованному курсору тачпада: программа обновит окно сама.
            if hand.cursor().is_some() {
                window.refresh();
            }
            return hand.commands().into_iter().for_each(send);
        }
        if lock(&hand).active() {
            act(&hand, window, |h| h.moved(local(ev.position)));
        }
    });
    let hand = pane.hand.clone();
    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, _| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        if lock(&hand).grabbed() {
            let at = local(ev.position);
            return act(&hand, window, |h| mouse_button(ev.button).into_iter().for_each(|b| h.press(b, false, at)));
        }
        if ev.button == MouseButton::Left && lock(&hand).active() {
            act(&hand, window, |h| h.up(Instant::now()));
        }
    });
    let hand = pane.hand.clone();
    window.on_mouse_event(move |ev: &ScrollEvent, phase, window, _| {
        if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
            return;
        }
        // Щелчок колеса — три строки у GPUI и 15 точек у программ Linux.
        let ((dx, dy), source) = match ev.delta {
            ScrollDelta::Pixels(p) => ((p.x.as_f32() / unit(), p.y.as_f32() / unit()), AxisSource::Continuous),
            ScrollDelta::Lines(p) => ((p.x * 5.0, p.y * 5.0), AxisSource::Wheel),
            ScrollDelta::Pages(p) => {
                let page = hitbox.size.map(|side| side.as_f32() / unit());
                ((p.x * page.width, p.y * page.height), AxisSource::Continuous)
            }
        };
        act(&hand, window, |h| h.wheel(local(ev.position), (-dx, -dy), source));
    });
}

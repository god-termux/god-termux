//! GPUI-отрисовка мультипанельного пространства (`SplitLayout` + `PaneView` из Java `god-termux`).
//!
//! В однопанельном режиме рисует терминал напрямую без шапки и рамок (нулевой оверхед).
//! При 2..4 панелях раскладывает их по бинарному дереву `PaneManager`:
//! - мини-шапка 20dp (`#CC1A1A1A`): ручка перетаскивания (GRIP + заголовок) и кнопки `|`, `—`, `×`;
//! - цветная рамка 2dp (100% альфа у фокусной, ~27% у остальных);
//! - перетаскиваемые разделители 8dp с зоной касания 24dp;
//! - drag & drop заголовка панели с предпросмотром 5 зон сброса и плавающей плашкой.

use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, div, px, rgb, rgba, AnyElement, App, DispatchPhase, HitboxBehavior, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    StatefulInteractiveElement, Styled, TouchDragEvent, TouchPhase, Window,
};

use crate::{
    icons::{icon_pane_close, icon_pane_grip, icon_pane_split_down, icon_pane_split_right},
    renderer::{
        render_terminal_canvas, CanvasAction, RendererCache, SessionSnapshotTarget,
        TerminalPaintInput,
    },
    split::{
        DividerLayout, DropZone, PaneLayoutRect, SplitOrientation, SplitRect, DIVIDER_DP,
        HEADER_HEIGHT_DP, TOUCH_ZONE_DP,
    },
    ui_chrome::{CommandSink, UiCommand},
};

/// Состояние активного drag & drop заголовка панели (перестыковка / обмен).
#[derive(Clone, Debug)]
pub struct PaneDragState {
    pub src_pane_id: u32,
    pub src_color: u32,
    pub src_title: String,
    pub drag_x: f32,
    pub drag_y: f32,
    pub drop_target: Option<u32>,
    pub drop_zone: Option<DropZone>,
}

/// Действия от жестов разделителей и перетаскивания заголовка панели.
#[derive(Clone, Debug)]
pub enum SplitAction {
    FocusPane(u32),
    ResizeDivider { path: Vec<bool>, ratio: f32 },
    DragMove { pane_id: u32, local_x: f32, local_y: f32 },
    DragEnd { commit: bool },
}

pub type SplitSink = Rc<dyn Fn(SplitAction, &mut Window, &mut App)>;

/// Описание одной видимой панели для рендера.
pub struct PaneRenderSpec {
    pub pane_id: u32,
    pub rect: SplitRect,
    pub title: String,
    pub color: u32,
    pub focused: bool,
    pub target: Arc<Mutex<Option<SessionSnapshotTarget>>>,
    pub cache: Arc<Mutex<RendererCache>>,
    pub paint_input: TerminalPaintInput,
}

/// Входные параметры отрисовки всего мультипанельного контейнера.
pub struct SplitWorkspaceProps {
    pub panes: Vec<PaneRenderSpec>,
    pub dividers: Vec<DividerLayout>,
    pub show_titles: bool,
    pub can_split: bool,
    pub drag: Option<PaneDragState>,
    pub bounds_out: Arc<Mutex<SplitRect>>,
    pub modal_or_drawer_open: bool,
}

fn rgb_hsla(color: u32, alpha: f32) -> Hsla {
    let base: Hsla = rgb(color).into();
    base.opacity(alpha)
}

/// Рисует корневой контейнер рабочей области (1 панель или 2..4 сплит-панели).
pub fn render_split_workspace(
    mut props: SplitWorkspaceProps,
    on_action: Rc<dyn Fn(CanvasAction, &mut Window, &mut App)>,
    on_cmd: CommandSink,
    on_split: SplitSink,
) -> AnyElement {
    let _p = crate::prof::scope("split.render");
    let bounds_out = props.bounds_out.clone();

    // Фоновый сенсор точных экранных координат и размера рабочей области.
    let bounds_probe = canvas(
        move |bounds, _window, _cx| {
            if let Ok(mut b) = bounds_out.lock() {
                *b = SplitRect::new(
                    bounds.origin.x.as_f32(),
                    bounds.origin.y.as_f32(),
                    bounds.size.width.as_f32(),
                    bounds.size.height.as_f32(),
                );
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0();

    // Однопанельный режим: без шапки, рамок и разделителей.
    if props.panes.len() <= 1 {
        let single = props.panes.pop().map(|p| {
            render_terminal_canvas(p.target, p.cache, p.paint_input, on_action)
        });
        return div()
            .size_full()
            .relative()
            .child(bounds_probe)
            .children(single)
            .into_any_element();
    }

    let container_bounds = props
        .bounds_out
        .lock()
        .map(|b| *b)
        .unwrap_or_else(|_| SplitRect::new(0.0, 0.0, 360.0, 640.0));
    let drag_src = props.drag.as_ref().map(|d| d.src_pane_id);
    let pane_rects: Vec<PaneLayoutRect> = props
        .panes
        .iter()
        .map(|p| PaneLayoutRect {
            pane_id: p.pane_id,
            rect: p.rect,
        })
        .collect();

    let mut root = div()
        .id("split-workspace")
        .size_full()
        .relative()
        .overflow_hidden()
        .child(bounds_probe);

    for pane in props.panes {
        let is_dragged = drag_src == Some(pane.pane_id);
        root = root.child(render_pane(
            pane,
            props.show_titles,
            props.can_split,
            is_dragged,
            props.bounds_out.clone(),
            props.modal_or_drawer_open,
            on_action.clone(),
            on_cmd.clone(),
            on_split.clone(),
        ));
    }

    for (idx, divider) in props.dividers.into_iter().enumerate() {
        root = root.child(render_divider(
            idx,
            divider,
            props.bounds_out.clone(),
            props.modal_or_drawer_open,
            on_split.clone(),
        ));
    }

    if let Some(drag) = props.drag {
        root = root.child(render_drag_overlay(&drag, &pane_rects, container_bounds));
    }

    root.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_pane(
    pane: PaneRenderSpec,
    show_titles: bool,
    can_split: bool,
    is_dragged: bool,
    bounds_out: Arc<Mutex<SplitRect>>,
    modal_or_drawer_open: bool,
    on_action: Rc<dyn Fn(CanvasAction, &mut Window, &mut App)>,
    on_cmd: CommandSink,
    on_split: SplitSink,
) -> AnyElement {
    let pane_id = pane.pane_id;
    let rect = pane.rect;
    let border_alpha = if pane.focused { 1.0 } else { 70.0 / 255.0 };
    let border_color = rgb_hsla(pane.color, border_alpha);
    let icon_color: Hsla = rgb(0xDDDDDD).into();
    let split_icon_color = if can_split {
        icon_color
    } else {
        icon_color.opacity(90.0 / 255.0)
    };

    let cmd_right = on_cmd.clone();
    let cmd_down = on_cmd.clone();
    let cmd_close = on_cmd;

    // Сенсор перетаскивания заголовка (drag & drop панели) и тапа для фокуса.
    let handle_sensor = canvas(
        |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_bounds, hitbox, window, _cx| {
            if modal_or_drawer_open {
                return;
            }
            let hb_down = hitbox.clone();
            let split_down = on_split.clone();
            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && ev.button == MouseButton::Left
                    && !window.default_prevented()
                    && hb_down.is_hovered(window)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    split_down(SplitAction::FocusPane(pane_id), window, cx);
                }
            });

            let hb_drag = hitbox;
            let split_drag = on_split.clone();
            let bounds_ref = bounds_out.clone();
            let dragging = Arc::new(Mutex::new(false));
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                match ev.phase {
                    TouchPhase::Started => {
                        if !hb_drag.is_hovered(window) || window.default_prevented() {
                            return;
                        }
                        if let Ok(mut d) = dragging.lock() {
                            *d = true;
                        }
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    TouchPhase::Moved => {
                        let active = dragging.lock().map(|d| *d).unwrap_or(false);
                        if !active {
                            return;
                        }
                        let dist = (ev.position.x.as_f32() - ev.start_position.x.as_f32())
                            .hypot(ev.position.y.as_f32() - ev.start_position.y.as_f32());
                        if dist > 8.0 {
                            let origin = bounds_ref
                                .lock()
                                .map(|b| (b.x, b.y))
                                .unwrap_or((0.0, 0.0));
                            split_drag(
                                SplitAction::DragMove {
                                    pane_id,
                                    local_x: ev.position.x.as_f32() - origin.0,
                                    local_y: ev.position.y.as_f32() - origin.1,
                                },
                                window,
                                cx,
                            );
                        }
                        cx.stop_propagation();
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        let active = dragging
                            .lock()
                            .map(|mut d| std::mem::replace(&mut *d, false))
                            .unwrap_or(false);
                        if !active {
                            return;
                        }
                        let commit = ev.phase == TouchPhase::Ended;
                        let dist = (ev.position.x.as_f32() - ev.start_position.x.as_f32())
                            .hypot(ev.position.y.as_f32() - ev.start_position.y.as_f32());
                        if dist > 8.0 {
                            split_drag(SplitAction::DragEnd { commit }, window, cx);
                        } else if commit {
                            split_drag(SplitAction::FocusPane(pane_id), window, cx);
                        }
                        cx.stop_propagation();
                    }
                }
            });
        },
    )
    .absolute()
    .inset_0();

    let header = div()
        .w_full()
        .h(px(HEADER_HEIGHT_DP))
        .bg(rgba(0x1A1A1ACC))
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .occlude()
        .child(
            div()
                .id(("pane-handle", pane_id))
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .child(
                    div()
                        .w(px(22.0))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(icon_pane_grip(14.0, icon_color)),
                )
                .when(show_titles, |el| {
                    el.child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(10.0))
                            .text_color(rgb(0xDDDDDD))
                            .truncate()
                            .child(pane.title),
                    )
                })
                .child(handle_sensor),
        )
        .child(
            div()
                .id(("pane-split-right", pane_id))
                .w(px(26.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .active(|s| s.opacity(0.6))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cmd_right(
                        UiCommand::SplitPane {
                            pane_id,
                            orientation: SplitOrientation::Horizontal,
                        },
                        window,
                        cx,
                    );
                })
                .child(icon_pane_split_right(14.0, split_icon_color)),
        )
        .child(
            div()
                .id(("pane-split-down", pane_id))
                .w(px(26.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .active(|s| s.opacity(0.6))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cmd_down(
                        UiCommand::SplitPane {
                            pane_id,
                            orientation: SplitOrientation::Vertical,
                        },
                        window,
                        cx,
                    );
                })
                .child(icon_pane_split_down(14.0, split_icon_color)),
        )
        .child(
            div()
                .id(("pane-close", pane_id))
                .w(px(26.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .active(|s| s.opacity(0.6))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cmd_close(UiCommand::ClosePane(pane_id), window, cx);
                })
                .child(icon_pane_close(13.0, icon_color)),
        );

    let term = render_terminal_canvas(pane.target, pane.cache, pane.paint_input, on_action);

    div()
        .id(("split-pane", pane_id))
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.w))
        .h(px(rect.h))
        .overflow_hidden()
        .flex()
        .flex_col()
        .when(is_dragged, |d| d.opacity(0.45))
        .child(header)
        .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(term))
        // Рамка фокуса поверх панели без перехвата касаний.
        .child(
            div()
                .absolute()
                .inset_0()
                .border_2()
                .border_color(border_color),
        )
        .into_any_element()
}

fn render_divider(
    idx: usize,
    divider: DividerLayout,
    bounds_out: Arc<Mutex<SplitRect>>,
    modal_or_drawer_open: bool,
    on_split: SplitSink,
) -> AnyElement {
    let horizontal = divider.orientation == SplitOrientation::Horizontal;
    let expand = ((TOUCH_ZONE_DP - DIVIDER_DP) * 0.5).max(0.0);
    let zone = if horizontal {
        divider.gap.inset(-expand, 0.0)
    } else {
        divider.gap.inset(0.0, -expand)
    };
    let bar = if horizontal {
        divider.gap.inset(DIVIDER_DP * 0.3, DIVIDER_DP * 0.15)
    } else {
        divider.gap.inset(DIVIDER_DP * 0.15, DIVIDER_DP * 0.3)
    };
    let div_clone = divider.clone();

    let drag_sensor = canvas(
        |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_bounds, hitbox, window, _cx| {
            if modal_or_drawer_open {
                return;
            }
            let dragging = Arc::new(Mutex::new(false));
            let on_split = on_split.clone();
            let bounds_ref = bounds_out.clone();
            let d = div_clone.clone();
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                match ev.phase {
                    TouchPhase::Started => {
                        if !hitbox.is_hovered(window) || window.default_prevented() {
                            return;
                        }
                        if let Ok(mut g) = dragging.lock() {
                            *g = true;
                        }
                        let origin = bounds_ref
                            .lock()
                            .map(|b| (b.x, b.y))
                            .unwrap_or((0.0, 0.0));
                        if let Some(ratio) = d.ratio_for_point(
                            ev.position.x.as_f32() - origin.0,
                            ev.position.y.as_f32() - origin.1,
                        ) {
                            on_split(
                                SplitAction::ResizeDivider {
                                    path: d.path.clone(),
                                    ratio,
                                },
                                window,
                                cx,
                            );
                        }
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    TouchPhase::Moved => {
                        if !dragging.lock().map(|g| *g).unwrap_or(false) {
                            return;
                        }
                        let origin = bounds_ref
                            .lock()
                            .map(|b| (b.x, b.y))
                            .unwrap_or((0.0, 0.0));
                        if let Some(ratio) = d.ratio_for_point(
                            ev.position.x.as_f32() - origin.0,
                            ev.position.y.as_f32() - origin.1,
                        ) {
                            on_split(
                                SplitAction::ResizeDivider {
                                    path: d.path.clone(),
                                    ratio,
                                },
                                window,
                                cx,
                            );
                        }
                        cx.stop_propagation();
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        if dragging
                            .lock()
                            .map(|mut g| std::mem::replace(&mut *g, false))
                            .unwrap_or(false)
                        {
                            cx.stop_propagation();
                        }
                    }
                }
            });
        },
    )
    .absolute()
    .left(px(zone.x))
    .top(px(zone.y))
    .w(px(zone.w))
    .h(px(zone.h));

    div()
        .id(("split-divider", idx))
        .absolute()
        .inset_0()
        .child(
            div()
                .absolute()
                .left(px(bar.x))
                .top(px(bar.y))
                .w(px(bar.w))
                .h(px(bar.h))
                .rounded(px(DIVIDER_DP * 0.5))
                .bg(rgba(0x88888866)),
        )
        .child(drag_sensor)
        .into_any_element()
}

fn render_drag_overlay(
    drag: &PaneDragState,
    pane_rects: &[PaneLayoutRect],
    container: SplitRect,
) -> AnyElement {
    let preview_el = drag.drop_target.and_then(|target_id| {
        let zone = drag.drop_zone?;
        let target = pane_rects.iter().find(|r| r.pane_id == target_id)?;
        let preview = target.rect.drop_preview(zone).inset(3.0, 3.0);
        Some(
            div()
                .absolute()
                .left(px(preview.x))
                .top(px(preview.y))
                .w(px(preview.w))
                .h(px(preview.h))
                .rounded(px(6.0))
                .bg(rgb_hsla(drag.src_color, 90.0 / 255.0))
                .border_2()
                .border_color(rgb_hsla(drag.src_color, 1.0)),
        )
    });

    let title = if drag.src_title.is_empty() {
        "bash"
    } else {
        drag.src_title.as_str()
    };
    let label = if drag.drop_zone == Some(DropZone::Center) {
        format!("⇆ {title}")
    } else {
        title.to_string()
    };
    let est_w = ((label.chars().count() as f32) * 8.0 + 28.0)
        .clamp(90.0, (container.w - 8.0).max(90.0));
    let ghost_h = 30.0;
    let cx = drag
        .drag_x
        .clamp(est_w * 0.5 + 4.0, (container.w - est_w * 0.5 - 4.0).max(est_w * 0.5 + 4.0));
    let cy = (drag.drag_y - 36.0)
        .clamp(ghost_h * 0.5, (container.h - ghost_h * 0.5).max(ghost_h * 0.5));

    let ghost = div()
        .absolute()
        .left(px(cx - est_w * 0.5))
        .top(px(cy - ghost_h * 0.5))
        .w(px(est_w))
        .h(px(ghost_h))
        .rounded(px(8.0))
        .bg(rgba(0x263238EE))
        .border_2()
        .border_color(rgb_hsla(drag.src_color, 1.0))
        .flex()
        .items_center()
        .justify_center()
        .px(px(10.0))
        .text_size(px(13.0))
        .text_color(rgb(0xFFFFFF))
        .truncate()
        .child(label);

    div()
        .absolute()
        .inset_0()
        .children(preview_el)
        .child(ghost)
        .into_any_element()
}

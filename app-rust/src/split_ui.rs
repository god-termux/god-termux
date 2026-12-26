//! GPUI-отрисовка мультипанельного пространства (`SplitLayout` + `PaneView` из Java `god-termux`).
//!
//! В однопанельном режиме рисует терминал напрямую без шапки и рамок (нулевой оверхед).
//! При 2..4 панелях раскладывает их по бинарному дереву `PaneManager`:
//! - мини-шапка 28dp (`#CC1A1A1A`): ручка перетаскивания (GRIP + заголовок) и кнопки `|`, `—`, `×`;
//! - цветная рамка 2dp (100% альфа у фокусной, ~27% у остальных);
//! - перетаскиваемые разделители 8dp с зоной касания 24dp;
//! - drag & drop заголовка панели с предпросмотром 5 зон сброса и плавающей плашкой.

use std::{
    cell::Cell,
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
    icons::{icon_chevron_down, icon_pane_close, icon_pane_grip, icon_pane_split_down, icon_pane_split_right},
    renderer::{
        render_terminal_canvas, CanvasAction, RendererCache, SessionSnapshotTarget,
        TerminalPaintInput,
    },
    split::{
        DividerLayout, DropZone, PaneLayoutRect, SplitNode, SplitOrientation, SplitRect,
        DIVIDER_DP, HEADER_HEIGHT_DP, PANE_BORDER_DP, TOUCH_ZONE_DP,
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
    OpenSessions(u32),
    ResizeDivider {
        path: Vec<bool>,
        ratio: f32,
        commit: bool,
    },
    CancelResize,
    DragMove {
        pane_id: u32,
        local_x: f32,
        local_y: f32,
    },
    DragEnd {
        commit: bool,
    },
}

pub type SplitSink = Rc<dyn Fn(SplitAction, &mut Window, &mut App)>;

/// Описание одной видимой панели для рендера.
pub struct PaneRenderSpec {
    pub pane_id: u32,
    pub title: String,
    pub color: u32,
    pub focused: bool,
    pub target: Arc<Mutex<Option<SessionSnapshotTarget>>>,
    pub cache: Arc<Mutex<RendererCache>>,
    pub paint_input: TerminalPaintInput,
    pub window: Option<crate::wayland::Pane>,
}

/// Входные параметры отрисовки всего мультипанельного контейнера.
pub struct SplitWorkspaceProps {
    pub panes: Vec<PaneRenderSpec>,
    pub tree: SplitNode,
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

/// Терминал или окно программы.
fn render_content(
    window: Option<crate::wayland::Pane>,
    target: Arc<Mutex<Option<SessionSnapshotTarget>>>,
    cache: Arc<Mutex<RendererCache>>,
    input: TerminalPaintInput,
    on_action: Rc<dyn Fn(CanvasAction, &mut Window, &mut App)>,
) -> AnyElement {
    match window {
        Some(window) => crate::wayland::render(window, cache, input, on_action).into_any_element(),
        None => render_terminal_canvas(target, cache, input, on_action).into_any_element(),
    }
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

    // Single-pane mode needs no second layout pass.
    if props.panes.len() <= 1 {
        let single = props
            .panes
            .pop()
            .map(|p| render_content(p.window, p.target, p.cache, p.paint_input, on_action));
        return div()
            .size_full()
            .relative()
            .children(single)
            .into_any_element();
    }
    // IME, rotation, toolbar and selection changes are reflected in this frame.
    // Resolve the absolute child rectangles only after the parent has been laid out.
    canvas(
        move |bounds, window, cx| {
            let container = SplitRect::new(
                bounds.origin.x.as_f32(),
                bounds.origin.y.as_f32(),
                bounds.size.width.as_f32(),
                bounds.size.height.as_f32(),
            );
            *bounds_out.lock().unwrap_or_else(|e| e.into_inner()) = container;
            let mut content = render_panes(props, container, on_action, on_cmd, on_split);
            content.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            content
        },
        |_, mut content, window, cx| content.paint(window, cx),
    )
    .size_full()
    .into_any_element()
}

fn render_panes(
    props: SplitWorkspaceProps,
    container_bounds: SplitRect,
    on_action: Rc<dyn Fn(CanvasAction, &mut Window, &mut App)>,
    on_cmd: CommandSink,
    on_split: SplitSink,
) -> AnyElement {
    let drag_src = props.drag.as_ref().map(|d| d.src_pane_id);
    let local = SplitRect::new(0., 0., container_bounds.w, container_bounds.h);
    let (pane_rects, dividers) = props.tree.layout(local);
    let mut root = div()
        .id("split-workspace")
        .w(px(local.w))
        .h(px(local.h))
        .relative()
        .overflow_hidden();

    for (pane, layout) in props.panes.into_iter().zip(&pane_rects) {
        debug_assert_eq!(pane.pane_id, layout.pane_id);
        let is_dragged = drag_src == Some(pane.pane_id);
        root = root.child(render_pane(
            pane,
            layout.rect,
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

    for (idx, divider) in dividers.into_iter().enumerate() {
        root = root.child(render_divider(
            idx,
            divider,
            container_bounds,
            pane_rects.clone(),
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
    rect: SplitRect,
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
    let show_split = can_split && rect.w >= 142.;
    let border_alpha = if pane.focused { 1.0 } else { 70.0 / 255.0 };
    let border_color = rgb_hsla(pane.color, border_alpha);
    let icon_color: Hsla = rgb(0xDDDDDD).into();

    let cmd_right = on_cmd.clone();
    let cmd_down = on_cmd.clone();
    let cmd_close = on_cmd;

    // Сенсор перетаскивания заголовка (drag & drop панели) и тапа для фокуса.
    let handle_sensor = canvas(
        |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_bounds, hitbox, window, cx| {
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
                    split_down(SplitAction::OpenSessions(pane_id), window, cx);
                }
            });

            let hb_drag = hitbox;
            let split_drag = on_split.clone();
            let bounds_ref = bounds_out.clone();
            // GPUI rebuilds listeners on every paint. Keep ownership across frames.
            let grip =
                window.use_keyed_state(("split-grip", pane_id), cx, |_, _| Cell::new(None::<bool>));
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if ev.phase == TouchPhase::Started {
                    if !hb_drag.is_hovered(window) || window.default_prevented() {
                        return;
                    }
                    grip.read(cx).set(Some(false));
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                let Some(moved) = grip.read(cx).get() else {
                    return;
                };
                let distance = (ev.position.x.as_f32() - ev.start_position.x.as_f32())
                    .hypot(ev.position.y.as_f32() - ev.start_position.y.as_f32());
                let dragging = moved || distance > 8.;
                let ended = ev.phase == TouchPhase::Ended;
                let cancelled = ev.phase == TouchPhase::Cancelled;
                grip.read(cx)
                    .set((!ended && !cancelled).then_some(dragging));
                cx.stop_propagation();
                if dragging && !cancelled {
                    let origin = *bounds_ref.lock().unwrap_or_else(|e| e.into_inner());
                    split_drag(
                        SplitAction::DragMove {
                            pane_id,
                            local_x: ev.position.x.as_f32() - origin.x,
                            local_y: ev.position.y.as_f32() - origin.y,
                        },
                        window,
                        cx,
                    );
                }
                if ended || cancelled {
                    if dragging {
                        split_drag(SplitAction::DragEnd { commit: ended }, window, cx);
                    } else if ended {
                        split_drag(SplitAction::OpenSessions(pane_id), window, cx);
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
                            .text_size(px(12.0))
                            .text_color(rgb(0xDDDDDD))
                            .truncate()
                            .child(pane.title),
                    )
                })
                .when(rect.w >= 96., |el| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .pr(px(4.))
                            .child(icon_chevron_down(12., icon_color)),
                    )
                })
                .child(handle_sensor),
        )
        .when(show_split, |header| {
            header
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
                        .child(icon_pane_split_right(14.0, icon_color)),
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
                        .child(icon_pane_split_down(14.0, icon_color)),
                )
        })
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
                    cmd_close(UiCommand::AskClosePane(pane_id), window, cx);
                })
                .child(icon_pane_close(13.0, icon_color)),
        );

    let term = render_content(pane.window, pane.target, pane.cache, pane.paint_input, on_action);

    div()
        .id(("split-pane", pane_id))
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.w))
        .h(px(rect.h))
        // The border participates in layout. No pixels of the grid sit beneath it.
        .border(px(PANE_BORDER_DP))
        .border_color(border_color)
        .overflow_hidden()
        .flex()
        .flex_col()
        .when(is_dragged, |d| d.opacity(0.45))
        .child(header)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .pl(px(2.))
                .py(px(1.))
                .overflow_hidden()
                .child(term),
        )
        .into_any_element()
}

fn render_divider(
    idx: usize,
    divider: DividerLayout,
    container: SplitRect,
    panes: Vec<PaneLayoutRect>,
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
    let drag_sensor = canvas(
        |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_bounds, hitbox, window, cx| {
            if modal_or_drawer_open {
                return;
            }
            let grab = window.use_keyed_state(("split-resize", idx), cx, |_, _| {
                Cell::new(None::<(f32, f32)>)
            });
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if ev.phase == TouchPhase::Started {
                    if !hitbox.is_hovered(window) || window.default_prevented() {
                        return;
                    }
                    let x = ev.start_position.x.as_f32() - container.x;
                    let y = ev.start_position.y.as_f32() - container.y;
                    // Expanded touch zones must not steal a header button or a grip.
                    if panes.iter().any(|p| {
                        p.rect.contains(x, y) && y < p.rect.y + PANE_BORDER_DP + HEADER_HEIGHT_DP
                    }) {
                        return;
                    }
                    grab.read(cx)
                        .set(Some((divider.gap.center_x(), divider.gap.center_y())));
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                let Some((x, y)) = grab.read(cx).get() else {
                    return;
                };
                cx.stop_propagation();
                let commit = ev.phase == TouchPhase::Ended;
                if commit || ev.phase == TouchPhase::Cancelled {
                    grab.read(cx).set(None);
                }
                let dx = ev.position.x.as_f32() - ev.start_position.x.as_f32();
                let dy = ev.position.y.as_f32() - ev.start_position.y.as_f32();
                let ratio = divider.ratio_for_point(x + dx, y + dy);
                if ev.phase == TouchPhase::Cancelled || ratio.is_none() {
                    on_split(SplitAction::CancelResize, window, cx);
                } else if let Some(ratio) = ratio {
                    on_split(
                        SplitAction::ResizeDivider {
                            path: divider.path.clone(),
                            ratio,
                            commit,
                        },
                        window,
                        cx,
                    );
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
    let est_w =
        ((label.chars().count() as f32) * 8.0 + 28.0).clamp(90.0, (container.w - 8.0).max(90.0));
    let ghost_h = 30.0;
    let cx = drag.drag_x.clamp(
        est_w * 0.5 + 4.0,
        (container.w - est_w * 0.5 - 4.0).max(est_w * 0.5 + 4.0),
    );
    let cy = (drag.drag_y - 36.0).clamp(
        ghost_h * 0.5,
        (container.h - ghost_h * 0.5).max(ghost_h * 0.5),
    );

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

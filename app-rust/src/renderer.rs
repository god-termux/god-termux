//! Высокопроизводительная GPU-отрисовка сетки терминала (`vt100::Screen`) и нативные жесты GPUI.
//!
//! Горячий путь кадра:
//! - пакетная заливка фоновых прямоугольников одинакового цвета (пропуск ячеек с базовым фоном);
//! - бесшовная векторно-квадовая отрисовка символов псевдографики и блоков `U+2500..=U+259F`;
//! - кеш сформированных сегментов строк и широких глифов (CJK / Emoji) с учётом ширины и стиля;
//! - стили курсора (`Block`, `Underline`, `Bar`) с миганием, полоса прокрутки `4dp` `#66FFFFFF`
//!   и ручки выделения с тем же геометрическим расчётом для отрисовки и hit-test.

use std::{
    borrow::Cow,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{
    canvas, fill, font, point, px, quad, rgb, size, BorderStyle, Bounds, DispatchPhase, Font,
    FontStyle, FontWeight, HitboxBehavior, Hsla, IntoElement, LongPressEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, PinchEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, SharedString, Styled, TextAlign, TextRun, TouchDragEvent, TouchPhase,
    UnderlineStyle, Window,
};

use crate::{
    config::{ColorPalette, CursorStyle},
    line_cache::LineCache,
    radial,
    session::{MouseReportKind, Session},
    theme::{argb, ThemePalette},
};

const DEFAULT_MONO_FAMILY: &str = "Droid Sans Mono";
pub const EDGE_SWIPE_GUTTER_DP: f32 = 22.0;
const DRAWER_SPAN_DP: f32 = 304.0;
const HANDLE_HIT_RADIUS_DP: f32 = 28.0;
const SCROLLBAR_WIDTH_DP: f32 = 4.0;
// Reserve this even without scrollback so the first scroll never reflows the grid.
pub(crate) const SCROLLBAR_GUTTER_DP: f32 = SCROLLBAR_WIDTH_DP + 2.0;

/// Действие высокого уровня, порождённое жестом на холсте терминала.
#[derive(Clone, Debug)]
pub enum CanvasAction {
    OpenUrlPrompt(String),
    ShowIme,
    HapticLongPress,
    /// Правая кнопка мыши: копирует выделенное, а без него вставляет.
    CopyOrPaste,
    /// Средняя кнопка мыши.
    Paste,
    DrawerDrag(Option<f32>),
    SetDrawerOpen(bool),
    StepFontSize(f32),
    Repaint,
    SelectionScroll(Option<SelectionScroll>),
    /// Третий тап с удержанием: показать радиальное меню макросов в точке.
    RadialStart(f32, f32),
    RadialMove(f32, f32),
    RadialEnd(f32, f32),
    RadialCancel,
    /// Первое касание нефокусной сплит-панели переводит фокус без передачи клика в терминал.
    FocusPane(u32),
}

/// Index is local to the viewport. After each tick the same cell points to a new line.
#[derive(Clone, Copy, Debug)]
pub struct SelectionScroll {
    pub pane_id: u32,
    pub session_id: u64,
    pub step: i32,
    pub idx: usize,
}

/// Выделение настоящей мышью: с нажатия до отпускания.
#[derive(Clone, Copy, Debug, PartialEq)]
enum MouseSelect {
    Off,
    /// Нажали в этой ячейке, но ещё не сдвинули.
    Pressed(usize),
    Selecting,
}

/// Кэш метрик моноширинной ячейки и состояния мультитач-жестов холста.
pub struct RendererCache {
    lines: LineCache,
    loaded_font_gen: u64,
    font_family: SharedString,
    cached_metrics_key: (SharedString, u32),
    pub cw: f32,
    pub ch: f32,
    pub origin_x: f32,
    pub origin_y: f32,
    selection_grab: Option<(f32, f32)>,
    selecting_word: bool,
    drawer_offset: Option<f32>,
    pinch_scale: f32,
    /// Кнопки, о нажатии которых знает программа: биты 1, 2 и 4.
    mouse_reported: u8,
    /// Последняя ячейка, о которой сообщили программе.
    mouse_cell: Option<(u16, u16)>,
    mouse_select: MouseSelect,
    radial: radial::Gesture,
}

impl Default for RendererCache {
    fn default() -> Self {
        Self {
            lines: LineCache::default(),
            loaded_font_gen: 0,
            font_family: SharedString::from(DEFAULT_MONO_FAMILY),
            cached_metrics_key: (SharedString::from(""), 0),
            cw: 8.4,
            ch: 19.0,
            origin_x: 0.0,
            origin_y: 0.0,
            selection_grab: None,
            selecting_word: false,
            drawer_offset: None,
            pinch_scale: 1.0,
            mouse_reported: 0,
            mouse_cell: None,
            mouse_select: MouseSelect::Off,
            radial: Default::default(),
        }
    }
}

impl RendererCache {
    /// Загружает пользовательский `~/.termux/font.ttf` в `TextSystem` при первом кадре или после `Reload`.
    pub fn ensure_font_loaded(
        &mut self,
        window: &mut Window,
        font_gen: u64,
        custom_font: Option<&[u8]>,
    ) {
        if self.loaded_font_gen == font_gen {
            return;
        }
        self.loaded_font_gen = font_gen;
        self.lines.clear();
        self.cached_metrics_key = (SharedString::from(""), 0);

        let Some(bytes) = custom_font else {
            self.font_family = SharedString::from(DEFAULT_MONO_FAMILY);
            return;
        };

        let parsed_family = extract_ttf_family_name(bytes);
        let before = window.text_system().all_font_names();
        if let Err(err) = window
            .text_system()
            .add_fonts(vec![Cow::Owned(bytes.to_vec())])
        {
            log::warn!("custom font load failed: {err}");
            self.font_family = SharedString::from(DEFAULT_MONO_FAMILY);
            return;
        }
        let after = window.text_system().all_font_names();
        let added = after.iter().find(|name| !before.contains(name)).cloned();

        if let Some(family) = parsed_family
            .filter(|f| after.iter().any(|a| a.eq_ignore_ascii_case(f)))
            .or(added)
            .or_else(|| extract_ttf_family_name(bytes))
        {
            self.font_family = SharedString::from(family);
        } else {
            self.font_family = SharedString::from(DEFAULT_MONO_FAMILY);
        }
    }

    /// Возвращает точные размеры ячейки `(cw, ch)` в логических пикселях для текущего шрифта и кегля.
    pub fn cell_metrics(&mut self, window: &mut Window, font_size: f32) -> (f32, f32) {
        let key = (self.font_family.clone(), font_size.to_bits());
        if self.cached_metrics_key == key {
            return (self.cw, self.ch);
        }
        self.lines.clear();
        let sample = "MMMMMMMMMM";
        let run = TextRun {
            len: sample.len(),
            font: font(self.font_family.clone()),
            color: rgb(0xFFFFFF).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped =
            window
                .text_system()
                .shape_line(sample.into(), px(font_size), &[run], None);
        let measured_cw = shaped.width.as_f32() / 10.0;
        let cw = if measured_cw > 1.0 {
            measured_cw
        } else {
            font_size * 0.605
        };
        let ch = (font_size * 1.34).ceil().max(10.0);

        self.cached_metrics_key = key;
        self.cw = cw;
        self.ch = ch;
        (cw, ch)
    }

    /// Переводит экранную точку в индекс ячейки `(row * cols + col)` и координаты `(row, col)`.
    pub fn point_to_cell(&self, pos: Point<Pixels>, rows: u16, cols: u16) -> (usize, u16, u16) {
        let r_max = rows.saturating_sub(1) as usize;
        let c_max = cols.saturating_sub(1) as usize;
        let rel_x = (pos.x.as_f32() - self.origin_x).max(0.0);
        let rel_y = (pos.y.as_f32() - self.origin_y).max(0.0);
        let row = ((rel_y / self.ch.max(1.0)).floor() as usize).min(r_max);
        let col = ((rel_x / self.cw.max(1.0)).floor() as usize).min(c_max);
        (row * (cols as usize) + col, row as u16, col as u16)
    }
}

/// Входные параметры отрисовки одного кадра терминального холста.
pub struct TerminalPaintInput {
    pub pane_id: u32,
    pub focused: bool,
    pub defer_resize: bool,
    pub font_size: f32,
    pub font_gen: u64,
    pub custom_font: Option<Arc<Vec<u8>>>,
    pub palette: ColorPalette,
    pub cursor_style: CursorStyle,
    pub cursor_blink_on: bool,
    pub drawer_open: bool,
    pub modal_open: bool,
    pub theme: ThemePalette,
    /// Отсюда вниз поверх терминала лежат прозрачные клавиши.
    pub cover: Option<Pixels>,
    /// Терминал под ними остаётся на месте, а строка с курсором повторяется на самом верху.
    pub glass: bool,
}

/// Строит интерактивный GPUI-холст терминала со всеми жестами (`tap`, `double-tap`, `long-press`,
/// `handle-drag`, `scroll + fling`, `pinch-zoom`, `left-edge drawer swipe` и `mouse reporting`).
pub fn render_terminal_canvas(
    session_arc: Arc<Mutex<Option<SessionSnapshotTarget>>>,
    cache_arc: Arc<Mutex<RendererCache>>,
    input: TerminalPaintInput,
    on_action: Rc<dyn Fn(CanvasAction, &mut Window, &mut gpui::App)>,
) -> impl IntoElement {
    let cache_for_prepaint = cache_arc.clone();
    let font_size_pre = input.font_size;
    let font_gen_pre = input.font_gen;
    let custom_font_pre = input.custom_font.clone();

    canvas(
        move |bounds, window, _cx| {
            let _p = crate::prof::scope("gfx.prepaint");
            let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            let mut cache = cache_for_prepaint.lock().unwrap_or_else(|e| e.into_inner());
            cache.ensure_font_loaded(
                window,
                font_gen_pre,
                custom_font_pre.as_deref().map(Vec::as_slice),
            );
            let (cw, ch) = cache.cell_metrics(window, font_size_pre);
            cache.origin_x = bounds.origin.x.as_f32();
            cache.origin_y = bounds.origin.y.as_f32();
            (hitbox, cw, ch)
        },
        move |bounds, (hitbox, cw, ch), window, cx| {
            if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                return;
            }
            let rows = (bounds.size.height.as_f32() / ch)
                .floor()
                .clamp(2.0, 240.0) as u16;
            let cols = ((bounds.size.width.as_f32() - SCROLLBAR_GUTTER_DP) / cw)
                .floor()
                .clamp(2.0, 320.0) as u16;

            // Do not hold the gesture/cache mutex across session access or GPUI paint.
            let (font_family, mut lines) = {
                let mut cache = cache_arc.lock().unwrap_or_else(|e| e.into_inner());
                (cache.font_family.clone(), std::mem::take(&mut cache.lines))
            };

            // 1. Обновление размеров сетки и GPU-отрисовка активного сеанса.
            let (mut shift, mut echo) = (0.0, None);
            if let Ok(mut guard) = session_arc.lock() {
                if let Some(target) = guard.as_mut() {
                    target.with_active_session(|session| {
                        if !input.defer_resize && session.held.is_none() && session.parser.screen().size() != (rows, cols) {
                            session.resize(rows, cols);
                        }
                        if session.held.is_some() {
                            // Терминал шириной с окно браузера: виден его низ, где курсор.
                            shift = (f32::from(session.parser.screen().size().0) * ch - bounds.size.height.as_f32()).max(0.0);
                        } else if let Some(top) = input.cover.filter(|_| input.focused) {
                            let up = lift(session, (top - bounds.origin.y).as_f32(), ch);
                            if !input.glass {
                                shift = up;
                            } else if up > 0.0 && session.scrollback_metrics().0 == 0 && !session.parser.screen().hide_cursor() {
                                echo = Some(f32::from(session.parser.screen().cursor_position().0) * ch);
                            }
                        }
                        let moved = bounds - point(px(0.), px(shift));
                        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                            paint_session_grid(window, cx, moved, bounds, session, &input, &font_family, &mut lines, cw, ch);
                            if let Some(mut snow) = session.snow.take() {
                                let more = crate::snow::paint(&mut snow, session, moved.origin, (cw, ch), &input.palette, &font_family, window, cx);
                                session.snow = more.then_some(snow);
                            }
                        });
                        if let Some(up) = echo {
                            let line = Bounds::new(bounds.origin, size(bounds.size.width, px(ch)));
                            window.with_content_mask(Some(gpui::ContentMask { bounds: line }), |window| {
                                window.paint_quad(fill(line, rgb(input.palette.bg)));
                                window.paint_quad(fill(line, input.theme.accent.opacity(0.18)));
                                paint_session_grid(window, cx, bounds - point(px(0.), px(up)), bounds, session, &input, &font_family, &mut lines, cw, ch);
                            });
                        }
                    });
                }
            }

            // Касания считают клетки по тому, что видно.
            let bounds = bounds - point(px(0.), px(shift));
            {
                let mut cache = cache_arc.lock().unwrap_or_else(|e| e.into_inner());
                cache.lines = lines;
                cache.origin_y = bounds.origin.y.as_f32();
            }

            // Когда открыто модальное окно или шторка полностью открыта, жесты холста не перехватываются.
            if !input.focused || input.modal_open || input.drawer_open {
                cache_arc.lock().unwrap().radial = Default::default();
            }
            if input.modal_open || input.drawer_open {
                return;
            }

            // 2. Регистрация нативных сенсорных и мышиных обработчиков GPUI.
            register_canvas_gestures(
                window,
                bounds,
                hitbox,
                input.pane_id,
                input.focused,
                rows,
                cols,
                cw,
                ch,
                session_arc.clone(),
                cache_arc.clone(),
                on_action.clone(),
            );
        },
    )
    .size_full()
}

/// Абстракция доступа к активному сеансу внутри общего ядра без циклической зависимости модулей.
pub struct SessionSnapshotTarget {
    access: Box<dyn FnMut(&mut dyn FnMut(&mut Session)) + Send>,
}

impl SessionSnapshotTarget {
    pub fn new(access: impl FnMut(&mut dyn FnMut(&mut Session)) + Send + 'static) -> Self {
        Self {
            access: Box::new(access),
        }
    }

    pub fn with_active_session(&mut self, mut f: impl FnMut(&mut Session)) {
        (self.access)(&mut f);
    }
}

/// На сколько поднять картинку, чтобы строка с курсором не попала под клавиши: они начинаются на высоте `room`.
/// Прокрутка вверх сначала возвращает спрятанные этим строки.
fn lift(session: &mut Session, room: f32, ch: f32) -> f32 {
    let scrolled = session.scrollback_metrics().0 as f32;
    let row = f32::from(session.parser.screen().cursor_position().0);
    ((row + 1.0 - scrolled) * ch - room).max(0.0)
}

#[allow(clippy::too_many_arguments)]
fn paint_session_grid(
    window: &mut Window,
    cx: &mut gpui::App,
    bounds: Bounds<Pixels>,
    // Место терминала без сдвига, для полосы прокрутки.
    frame: Bounds<Pixels>,
    session: &mut Session,
    input: &TerminalPaintInput,
    font_family: &SharedString,
    lines: &mut LineCache,
    cw: f32,
    ch: f32,
) {
    let _p = crate::prof::scope("gfx.grid");
    let origin_x = bounds.origin.x.as_f32();
    let origin_y = bounds.origin.y.as_f32();
    let (scroll_off, max_scroll) = session.scrollback_metrics();

    let effective_cursor_style = session.effective_cursor_style(input.cursor_style);
    let screen = session.parser.screen();
    let (rows, cols) = screen.size();
    let cursor_pos = screen.cursor_position();
    let show_cursor = scroll_off == 0 && !screen.hide_cursor() && input.cursor_blink_on;
    let default_bg = input.palette.bg;
    let selection = session.selection;
    let base = (max_scroll - scroll_off) * usize::from(cols);

    let rect = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));

    let mut runs: Vec<TextRun> = Vec::with_capacity(16);
    let mut seg_text = String::with_capacity(cols as usize * 4);

    let seen = window.content_mask().bounds;
    for r in 0..rows {
        let y = origin_y + f32::from(r) * ch;
        if px(y + ch) <= seen.top() || px(y) >= seen.bottom() {
            continue;
        }

        // Проход A: пакетная заливка фоновых прямоугольников строки.
        let mut bg_run_start: u16 = 0;
        let mut bg_run_color: Option<u32> = None;

        for c in 0..cols {
            let cell_bg = if let Some(cell) = screen.cell(r, c) {
                let idx = base + r as usize * cols as usize + c as usize;
                let (_, bg) = resolve_cell_colors(
                    cell,
                    &input.palette,
                    selection.is_some_and(|(a, b)| a <= idx && idx <= b),
                    show_cursor
                        && effective_cursor_style == CursorStyle::Block
                        && (cursor_pos == (r, c)
                            || (c > 0
                                && cursor_pos == (r, c - 1)
                                && cell.is_wide_continuation())),
                );
                if bg != default_bg {
                    Some(bg)
                } else {
                    None
                }
            } else {
                None
            };

            if cell_bg != bg_run_color {
                if let Some(prev_color) = bg_run_color {
                    let rx = origin_x + f32::from(bg_run_start) * cw;
                    let rw = f32::from(c - bg_run_start) * cw + 0.25;
                    window.paint_quad(fill(rect(rx, y, rw, ch + 0.25), rgb_u32(prev_color)));
                }
                bg_run_start = c;
                bg_run_color = cell_bg;
            }
        }
        if let Some(prev_color) = bg_run_color {
            let rx = origin_x + f32::from(bg_run_start) * cw;
            let rw = f32::from(cols - bg_run_start) * cw + 0.25;
            window.paint_quad(fill(rect(rx, y, rw, ch + 0.25), rgb_u32(prev_color)));
        }
    }

    // Подложка ручек выделения должна оставаться под символами всех строк.
    if let Some((a, b)) = selection.filter(|_| input.focused) {
        let handle_ink = input.theme.accent.opacity(0.50);
        let ring_ink = input.theme.accent.opacity(0.80);
        for (absolute, is_start) in [(a, true), (b, false)] {
            let Some(idx) = absolute.checked_sub(base) else { continue };
            if idx >= usize::from(rows) * usize::from(cols) {
                continue;
            }
            let (stem_x, stem_y, hx, hy) =
                selection_handle_geometry(origin_x, origin_y, rows, cols, cw, ch, idx, is_start);
            let top_y = stem_y.min(hy);
            let bot_y = (stem_y + ch).max(hy);
            window.paint_quad(fill(
                rect(stem_x - 0.5, top_y, 1.0, (bot_y - top_y).max(1.0)),
                handle_ink,
            ));
            window.paint_quad(fill(
                rect(
                    stem_x.min(hx) - 0.5,
                    hy - 0.5,
                    (stem_x - hx).abs() + 1.0,
                    1.0,
                ),
                handle_ink,
            ));
            window.paint_quad(quad(
                rect(hx - 9.0, hy - 9.0, 18.0, 18.0),
                px(9.0),
                input.theme.accent.opacity(0.22),
                px(1.25),
                ring_ink,
                BorderStyle::Solid,
            ));
        }
    }

    let typed = if scroll_off == 0 { session.input_colours() } else { Vec::new() };

    for r in 0..rows {
        let y = origin_y + f32::from(r) * ch;
        // Проход B: псевдографика/блоки U+2500..=U+259F и сегментированный шейпинг текста.
        runs.clear();
        seg_text.clear();
        let mut seg_start_col: u16 = 0;
        let mut c: u16 = 0;

        while c < cols {
            let Some(cell) = screen.cell(r, c) else {
                append_styled_str(
                    &mut seg_text,
                    &mut runs,
                    " ",
                    font_family,
                    false,
                    false,
                    false,
                    rgb_u32(input.palette.fg),
                );
                c += 1;
                continue;
            };

            if cell.is_wide_continuation() {
                c += 1;
                continue;
            }

            let idx = base + r as usize * cols as usize + c as usize;
            let is_block_cursor = show_cursor
                && effective_cursor_style == CursorStyle::Block
                && cursor_pos == (r, c);
            let is_selected = selection.is_some_and(|(a, b)| a <= idx && idx <= b);
            let (fg_rgb, _) = resolve_cell_colors(cell, &input.palette, is_selected, is_block_cursor);
            let fg_rgb = match typed.binary_search_by_key(&(r, c), |t| t.0) {
                Ok(i) if !is_selected && !is_block_cursor => typed[i].1,
                _ => fg_rgb,
            };
            let fg_hsla = apply_dim(rgb_u32(fg_rgb), cell.dim() && !is_block_cursor);

            let contents = cell.contents();
            if let Some(box_ch) = single_box_or_block_char(contents) {
                let cell_x = origin_x + f32::from(c) * cw;
                if paint_box_or_block(window, box_ch, cell_x, y, cw, ch, fg_hsla) {
                    append_styled_str(
                        &mut seg_text,
                        &mut runs,
                        " ",
                        font_family,
                        false,
                        false,
                        cell.underline(),
                        fg_hsla,
                    );
                    c += 1;
                    continue;
                }
            }

            if cell.is_wide() {
                flush_text_segment(
                    window,
                    cx,
                    lines,
                    &mut seg_text,
                    &mut runs,
                    origin_x + f32::from(seg_start_col) * cw,
                    y,
                    input.font_size,
                    cw,
                    ch,
                );
                if !contents.trim().is_empty() {
                    let wide_run = TextRun {
                        len: contents.len(),
                        font: build_font(font_family, cell.bold(), cell.italic()),
                        color: fg_hsla,
                        background_color: None,
                        underline: cell.underline().then(|| UnderlineStyle {
                            thickness: px(1.2),
                            color: Some(fg_hsla),
                            wavy: false,
                        }),
                        strikethrough: None,
                    };
                    let shaped = lines.shape(window, contents, &[wide_run], input.font_size, cw * 2.0);
                    let _ = shaped.paint(
                        point(px(origin_x + f32::from(c) * cw), px(y)),
                        px(ch),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                c = (c + 2).min(cols);
                seg_start_col = c;
                continue;
            }

            let glyph_str = if contents.is_empty() { " " } else { contents };
            append_styled_str(
                &mut seg_text,
                &mut runs,
                glyph_str,
                font_family,
                cell.bold(),
                cell.italic(),
                cell.underline(),
                fg_hsla,
            );
            c += 1;
        }

        flush_text_segment(
            window,
            cx,
            lines,
            &mut seg_text,
            &mut runs,
            origin_x + f32::from(seg_start_col) * cw,
            y,
            input.font_size,
            cw,
            ch,
        );
    }

    // Серая подсказка правее курсора.
    if let Some(((row, col), rest)) = session.suggestion().filter(|_| scroll_off == 0) {
        let block = show_cursor && effective_cursor_style == CursorStyle::Block;
        let (text, under) = ghost_text(&rest, usize::from(cols.saturating_sub(col)), block);
        if !text.is_empty() {
            let run = |len, rgb| TextRun {
                len,
                font: build_font(font_family, false, false),
                color: rgb_u32(rgb),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            // Буква под блочным курсором — цветом фона, как у обычного текста.
            let runs = [run(under, input.palette.bg), run(text.len() - under, 0x6c7086)];
            let runs: Vec<_> = runs.into_iter().filter(|r| r.len > 0).collect();
            let shaped = lines.shape(window, &text, &runs, input.font_size, cw);
            let x = origin_x + f32::from(col) * cw;
            let y = origin_y + f32::from(row) * ch;
            let _ = shaped.paint(point(px(x), px(y)), px(ch), TextAlign::Left, None, window, cx);
        }
    }

    // Курсор `Underline` / `Bar`.
    if show_cursor && cursor_pos.0 < rows && cursor_pos.1 < cols {
        let cx_px = origin_x + f32::from(cursor_pos.1) * cw;
        let cy_px = origin_y + f32::from(cursor_pos.0) * ch;
        let is_wide = screen
            .cell(cursor_pos.0, cursor_pos.1)
            .is_some_and(vt100::Cell::is_wide);
        let cursor_w = if is_wide { cw * 2.0 } else { cw };
        let cursor_color = rgb_u32(input.palette.cursor);

        match effective_cursor_style {
            CursorStyle::Block => {}
            CursorStyle::Underline => {
                let thickness = 2.0_f32.min(ch * 0.2);
                window.paint_quad(fill(
                    rect(cx_px, cy_px + ch - thickness, cursor_w, thickness),
                    cursor_color,
                ));
            }
            CursorStyle::Bar => {
                window.paint_quad(fill(rect(cx_px, cy_px, 2.0, ch), cursor_color));
            }
        }
    }

    // Полоса прокрутки `4dp` `#66FFFFFF` справа (показывается, когда в буфере есть история).
    if max_scroll > 0 {
        let total_lines = max_scroll as f32 + f32::from(rows);
        let bottom = input.cover.map_or(frame.bottom(), |top| top.clamp(frame.top(), frame.bottom()));
        let track_h = (bottom - frame.top()).as_f32();
        let thumb_h = ((f32::from(rows) / total_lines) * track_h)
            .clamp(24.0_f32.min(track_h), track_h);
        let progress_from_top = 1.0 - (scroll_off as f32 / max_scroll as f32).clamp(0.0, 1.0);
        let thumb_y = frame.top().as_f32() + progress_from_top * (track_h - thumb_h);
        let thumb_x = bounds.right().as_f32() - SCROLLBAR_WIDTH_DP - 1.0;

        window.paint_quad(quad(
            rect(thumb_x, thumb_y, SCROLLBAR_WIDTH_DP, thumb_h),
            px(SCROLLBAR_WIDTH_DP * 0.5),
            argb(0x66FFFFFF),
            px(0.0),
            gpui::transparent_black(),
            BorderStyle::Solid,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn flush_text_segment(
    window: &mut Window,
    cx: &mut gpui::App,
    lines: &mut LineCache,
    seg_text: &mut String,
    runs: &mut Vec<TextRun>,
    x: f32,
    y: f32,
    font_size: f32,
    cw: f32,
    ch: f32,
) {
    let _p = crate::prof::scope("gfx.text");
    if seg_text.is_empty() {
        runs.clear();
        return;
    }
    let has_ink = seg_text.bytes().any(|b| b != b' ')
        || runs.iter().any(|r| r.underline.is_some() || r.strikethrough.is_some());
    if has_ink {
        let shaped = lines.shape(window, seg_text, runs, font_size, cw);
        let _ = shaped.paint(
            point(px(x), px(y)),
            px(ch),
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }
    seg_text.clear();
    runs.clear();
}

#[allow(clippy::too_many_arguments)]
fn append_styled_str(
    seg_text: &mut String,
    runs: &mut Vec<TextRun>,
    s: &str,
    family: &SharedString,
    bold: bool,
    italic: bool,
    underline: bool,
    color: Hsla,
) {
    seg_text.push_str(s);
    let f = build_font(family, bold, italic);
    let ul = underline.then(|| UnderlineStyle {
        thickness: px(1.2),
        color: Some(color),
        wavy: false,
    });
    if let Some(last) = runs
        .last_mut()
        .filter(|r| r.color == color && r.font == f && r.underline == ul)
    {
        last.len += s.len();
    } else {
        runs.push(TextRun {
            len: s.len(),
            font: f,
            color,
            background_color: None,
            underline: ul,
            strikethrough: None,
        });
    }
}

#[inline]
fn build_font(family: &SharedString, bold: bool, italic: bool) -> Font {
    let mut f = font(family.clone());
    if bold {
        f.weight = FontWeight::BOLD;
    }
    if italic {
        f.style = FontStyle::Italic;
    }
    f
}

#[inline]
pub(crate) fn rgb_u32(c: u32) -> Hsla {
    rgb(c & 0x00FF_FFFF).into()
}

#[inline]
fn apply_dim(mut c: Hsla, dim: bool) -> Hsla {
    if dim {
        c.a *= 0.62;
    }
    c
}

/// Видимая часть подсказки и длина в байтах её буквы под блочным курсором.
fn ghost_text(rest: &str, room: usize, block: bool) -> (String, usize) {
    let text: String = rest.chars().take(room).collect();
    let under = text.chars().next().filter(|_| block).map_or(0, char::len_utf8);
    (text, under)
}

/// Вычисляет пару `(fg_rgb, bg_rgb)` ячейки с учётом 256-цветной палитры, `bold->bright`, `inverse`, выделения и курсора.
pub fn resolve_cell_colors(
    cell: &vt100::Cell,
    palette: &ColorPalette,
    is_selected: bool,
    is_block_cursor: bool,
) -> (u32, u32) {
    let mut fg = map_vt_color(cell.fgcolor(), palette.fg, &palette.ansi, cell.bold());
    let mut bg = map_vt_color(cell.bgcolor(), palette.bg, &palette.ansi, false);
    if cell.inverse() {
        std::mem::swap(&mut fg, &mut bg);
    }
    if is_selected {
        bg = blend_rgb(palette.bg, 0x007A_A7FF, 110);
        let brightness = ((bg >> 16) & 255) * 299 + ((bg >> 8) & 255) * 587 + (bg & 255) * 114;
        fg = if brightness >= 140_000 { 0x0010_1216 } else { 0x00FF_FFFF };
    } else if is_block_cursor {
        bg = palette.cursor;
        fg = palette.bg;
    }
    (fg, bg)
}

#[inline]
fn map_vt_color(c: vt100::Color, default_rgb: u32, ansi: &[u32; 256], bold_bright: bool) -> u32 {
    match c {
        vt100::Color::Default => default_rgb,
        vt100::Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
        vt100::Color::Idx(i) => {
            let idx = if bold_bright && i < 8 {
                (i + 8) as usize
            } else {
                i as usize
            };
            ansi[idx]
        }
    }
}

#[inline]
fn blend_rgb(base: u32, over: u32, alpha_255: u32) -> u32 {
    let inv = 255 - alpha_255;
    let r = (((base >> 16) & 0xFF) * inv + ((over >> 16) & 0xFF) * alpha_255) / 255;
    let g = (((base >> 8) & 0xFF) * inv + ((over >> 8) & 0xFF) * alpha_255) / 255;
    let b = ((base & 0xFF) * inv + (over & 0xFF) * alpha_255) / 255;
    (r << 16) | (g << 8) | b
}

/// Геометрия ручки выделения (общая для отрисовки и проверки попадания пальца).
#[allow(clippy::too_many_arguments)]
pub fn selection_handle_geometry(
    origin_x: f32,
    origin_y: f32,
    rows: u16,
    cols: u16,
    cw: f32,
    ch: f32,
    idx: usize,
    is_start: bool,
) -> (f32, f32, f32, f32) {
    let c = cols.max(1) as usize;
    let stem_x = origin_x + ((idx % c) as f32 + if is_start { 0.0 } else { 1.0 }) * cw;
    let stem_y = origin_y + (idx / c) as f32 * ch;
    let sign = if is_start { -1.0 } else { 1.0 };
    let min_x = origin_x + 10.0;
    let max_x = (origin_x + f32::from(cols) * cw - 10.0).max(min_x);
    let hx = (stem_x + sign * 11.0).clamp(min_x, max_x);
    let hy = if is_start {
        (stem_y - 13.0).max(origin_y + 9.0)
    } else {
        (stem_y + ch + 13.0).min(origin_y + f32::from(rows) * ch - 9.0)
    };
    (stem_x, stem_y, hx, hy)
}

/// Keep the grip offset in the interior, but let the fingertip itself reach
/// the first/last cell. A stationary finger at a vertical edge also scrolls.
fn selection_target(
    cache: &RendererCache,
    pos: Point<Pixels>,
    grab: (f32, f32),
    rows: u16,
    cols: u16,
    mouse: bool,
) -> (usize, i32) {
    let x = pos.x.as_f32() - cache.origin_x;
    let y = pos.y.as_f32() - cache.origin_y;
    let width = f32::from(cols) * cache.cw;
    let height = f32::from(rows) * cache.ch;
    // Мышь выходит за край сама, а пальцу для прокрутки нужна полоса у края.
    let edge = if mouse { 0.0 } else { (cache.ch * 0.75).min(height * 0.25) };
    let step = if y <= edge {
        1 + (-y / 24.).clamp(0., 3.) as i32
    } else if y >= height - edge {
        -1 - ((y - height) / 24.).clamp(0., 3.) as i32
    } else {
        0
    };
    let mut adjusted = pos - point(px(grab.0), px(grab.1));
    if x <= cache.cw * 0.5 || x >= width - cache.cw * 0.5 {
        adjusted.x = pos.x;
    }
    if step != 0 {
        adjusted.y = pos.y;
    }
    (cache.point_to_cell(adjusted, rows, cols).0, step)
}

/// Wait for a horizontal pan before opening the drawer. Claiming touch-down
/// would prevent long-press selection in the first columns.
pub fn register_drawer_swipe(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    hitbox: gpui::Hitbox,
    focused: bool,
    cache: Arc<Mutex<RendererCache>>,
    action: Rc<dyn Fn(CanvasAction, &mut Window, &mut gpui::App)>,
) {
    window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture || !focused || ev.source != gpui::ScrollSource::Touch
        {
            return;
        }
        let ScrollDelta::Pixels(delta) = ev.delta else {
            return;
        };
        let mut state = cache.lock().unwrap();
        if ev.touch_phase == TouchPhase::Started {
            state.drawer_offset = None;
            if !hitbox.is_hovered(window)
                || bounds.origin.x > px(32.)
                || ev.position.x - bounds.origin.x > px(EDGE_SWIPE_GUTTER_DP)
                || delta.x <= delta.y.abs()
            {
                return;
            }
            state.drawer_offset = Some(0.);
        }
        let Some(offset) = state.drawer_offset else {
            return;
        };
        let offset = (offset + delta.x.as_f32()).clamp(0., DRAWER_SPAN_DP);
        let ended = matches!(ev.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled);
        state.drawer_offset = (!ended).then_some(offset);
        drop(state);
        if ended {
            action(
                CanvasAction::SetDrawerOpen(
                    ev.touch_phase == TouchPhase::Ended && offset >= 76.,
                ),
                window,
                cx,
            );
        } else {
            action(CanvasAction::DrawerDrag(Some(offset)), window, cx);
        }
        cx.stop_propagation();
    });
}

/// Клавиши при событии мыши, как их ждут программы в терминале.
fn report_mods(mods: &gpui::Modifiers) -> u8 {
    u8::from(mods.shift) * 4 + u8::from(mods.alt) * 8 + u8::from(mods.control) * 16
}

/// Номер кнопки мыши у программ в терминале.
fn report_button(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn register_canvas_gestures(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    hitbox: gpui::Hitbox,
    pane_id: u32,
    focused: bool,
    rows: u16,
    cols: u16,
    cw: f32,
    ch: f32,
    session_arc: Arc<Mutex<Option<SessionSnapshotTarget>>>,
    cache_arc: Arc<Mutex<RendererCache>>,
    on_action: Rc<dyn Fn(CanvasAction, &mut Window, &mut gpui::App)>,
) {
    let move_selection = {
        let cache = cache_arc.clone();
        let target = session_arc.clone();
        let action = on_action.clone();
        Rc::new(move |pos, grab, window: &mut Window, cx: &mut gpui::App| {
            let (idx, step) = selection_target(&cache.lock().unwrap(), pos, grab, rows, cols, !window.last_input_was_touch());
            let mut scroll = None;
            if let Some(target) = target.lock().unwrap().as_mut() {
                target.with_active_session(|session| {
                    if session.selection.is_some() {
                        session.extend_selection_to(idx);
                        scroll = (step != 0).then_some(SelectionScroll {
                            pane_id,
                            session_id: session.id,
                            step,
                            idx,
                        });
                    }
                });
            }
            action(CanvasAction::SelectionScroll(scroll), window, cx);
            cx.stop_propagation();
        })
    };

    register_drawer_swipe(window, bounds, hitbox.clone(), focused, cache_arc.clone(), on_action.clone());

    // Let the first swipe scroll the touched pane, even if it was inactive.
    {
        let hitbox = hitbox.clone();
        let session_arc = session_arc.clone();
        let cache_arc = cache_arc.clone();
        let on_action = on_action.clone();
        window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                return;
            }
            if !focused && ev.touch_phase == TouchPhase::Started {
                on_action(CanvasAction::FocusPane(pane_id), window, cx);
            }
            if cache_arc.lock().unwrap().radial.open {
                cx.stop_propagation();
                return;
            }
            let dy_lines = match ev.delta {
                ScrollDelta::Pixels(p) => p.y.as_f32() / ch.max(1.0),
                ScrollDelta::Lines(p) => p.y,
                ScrollDelta::Pages(p) => p.y * rows as f32,
            };
            if dy_lines.abs() < 1e-4 {
                return;
            }
            let (_, row, col) = cache_arc
                .lock()
                .map(|c| c.point_to_cell(ev.position, rows, cols))
                .unwrap_or((0, 0, 0));

            let mut changed = false;
            if let Ok(mut s_guard) = session_arc.lock() {
                if let Some(target) = s_guard.as_mut() {
                    target.with_active_session(|session| {
                        changed = session.wheel(dy_lines, report_mods(&ev.modifiers), row, col);
                    });
                }
            }
            cx.stop_propagation();
            if changed {
                on_action(CanvasAction::Repaint, window, cx);
            }
        });
    }

    // A tap on an inactive pane focuses it without sending a terminal click.
    if !focused {
        let hb_down = hitbox.clone();
        let act_down = on_action.clone();
        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && !window.default_prevented()
                && hb_down.is_hovered(window)
                && report_button(ev.button).is_some()
            {
                window.prevent_default();
                cx.stop_propagation();
                act_down(CanvasAction::FocusPane(pane_id), window, cx);
            }
        });
        return;
    }

    // Give the third touch priority over selection grips, and grips priority over dividers.
    {
        let hitbox = hitbox.clone();
        let session_arc = session_arc.clone();
        let cache = cache_arc.clone();
        let on_action = on_action.clone();
        let move_selection = move_selection.clone();
        window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            if ev.phase != TouchPhase::Started {
                let mut state = cache.lock().unwrap();
                if let Some(start) = state.radial.holding {
                    let (x, y) = (ev.position.x.as_f32(), ev.position.y.as_f32());
                    let (sx, sy) = (ev.start_position.x.as_f32(), ev.start_position.y.as_f32());
                    // The event may reach us before the timer callback on a busy frame.
                    let show = ev.phase != TouchPhase::Cancelled
                        && start.elapsed() >= radial::HOLD
                        && state.radial.activate(start);
                    let open = state.radial.open;
                    let quick = state.radial.quick();
                    if ev.phase != TouchPhase::Moved || state.radial.too_far(x - sx, y - sy) {
                        state.radial = Default::default();
                    }
                    drop(state);
                    if show {
                        on_action(CanvasAction::RadialStart(sx, sy), window, cx);
                    }
                    match ev.phase {
                        TouchPhase::Moved if open => {
                            on_action(CanvasAction::RadialMove(x, y), window, cx)
                        }
                        TouchPhase::Ended if open => {
                            on_action(CanvasAction::RadialEnd(x, y), window, cx)
                        }
                        TouchPhase::Cancelled if open => {
                            on_action(CanvasAction::RadialCancel, window, cx)
                        }
                        TouchPhase::Ended if quick => handle_single_tap(
                            ev.start_position,
                            rows,
                            cols,
                            &session_arc,
                            &cache,
                            &on_action,
                            window,
                            cx,
                        ),
                        _ => {}
                    }
                    cx.stop_propagation();
                    return;
                }
            }
            match ev.phase {
                TouchPhase::Started => {
                    let now = std::time::Instant::now();
                    let sx = ev.start_position.x.as_f32();
                    let sy = ev.start_position.y.as_f32();
                    let mut state = cache.lock().unwrap();
                    state.selection_grab = None;
                    if !hitbox.is_hovered(window) {
                        state.radial = Default::default();
                        return;
                    }
                    let third = state.radial.begin(now, sx, sy);
                    drop(state);
                    if third {
                        window.prevent_default();
                        cx.stop_propagation();
                        let weak = Arc::downgrade(&cache);
                        let action = on_action.clone();
                        window
                            .spawn(cx, async move |cx| {
                                cx.background_executor()
                                    .timer(radial::HOLD.saturating_sub(now.elapsed()))
                                    .await;
                                let _ = cx.update(move |window, cx| {
                                    let Some(cache) = weak.upgrade() else {
                                        return;
                                    };
                                    if cache.lock().unwrap().radial.activate(now) {
                                        action(CanvasAction::RadialStart(sx, sy), window, cx);
                                    }
                                });
                            })
                            .detach();
                        return;
                    }
                    let ox = bounds.origin.x.as_f32();
                    let oy = bounds.origin.y.as_f32();
                    let mut grab = None;
                    if let Some(target) = session_arc.lock().unwrap().as_mut() {
                        target.with_active_session(|session| {
                            let Some((a, b)) = session.selection else {
                                return;
                            };
                            let base = session.viewport_start();
                            let mut best = HANDLE_HIT_RADIUS_DP * HANDLE_HIT_RADIUS_DP;
                            let width = usize::from(cols);
                            for (absolute, start) in [(a, true), (b, false)] {
                                let Some(p) = absolute.checked_sub(base) else {
                                    continue;
                                };
                                if p >= usize::from(rows) * width {
                                    continue;
                                }
                                let (_, _, hx, hy) =
                                    selection_handle_geometry(ox, oy, rows, cols, cw, ch, p, start);
                                let distance = (sx - hx).powi(2) + (sy - hy).powi(2);
                                if distance <= best {
                                    best = distance;
                                    let dx = sx - ox - (p % width) as f32 * cw - cw * 0.5;
                                    let dy = sy - oy - (p / width) as f32 * ch - ch * 0.5;
                                    grab = Some((dx, dy));
                                    session.grab_selection_handle(start);
                                }
                            }
                        });
                    }
                    if grab.is_some() {
                        cache.lock().unwrap().selection_grab = grab;
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }
                TouchPhase::Moved => {
                    let grab = cache.lock().unwrap().selection_grab;
                    if let Some(grab) = grab {
                        move_selection(ev.position, grab, window, cx);
                    }
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    if cache.lock().unwrap().selection_grab.take().is_some() {
                        on_action(CanvasAction::SelectionScroll(None), window, cx);
                        cx.stop_propagation();
                    }
                }
            }
        });
    }

    // 2. LongPressEvent: долгое нажатие выделяет слово + ведение без отрыва пальца расширяет выделение.
    {
        let session_arc = session_arc.clone();
        let cache_arc = cache_arc.clone();
        let on_action = on_action.clone();
        let move_selection = move_selection.clone();
        window.on_mouse_event(move |ev: &LongPressEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            match ev.phase {
                TouchPhase::Started => {
                    if !bounds.contains(&ev.start_position) {
                        return;
                    }
                    let idx = cache_arc
                        .lock()
                        .map(|c| c.point_to_cell(ev.position, rows, cols).0)
                        .unwrap_or(0);
                    let mut selected = false;
                    if let Ok(mut s_guard) = session_arc.lock() {
                        if let Some(target) = s_guard.as_mut() {
                            target.with_active_session(|session| {
                                if !session.mouse_reporting_active() {
                                    session.select_word_at(idx);
                                    selected = true;
                                }
                            });
                        }
                    }
                    if selected {
                        cache_arc.lock().unwrap().selecting_word = true;
                        window.prevent_default();
                        cx.stop_propagation();
                        on_action(CanvasAction::HapticLongPress, window, cx);
                        on_action(CanvasAction::Repaint, window, cx);
                    }
                }
                TouchPhase::Moved => {
                    if cache_arc.lock().unwrap().selecting_word {
                        move_selection(ev.position, (0., 0.), window, cx);
                    }
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    if std::mem::take(&mut cache_arc.lock().unwrap().selecting_word) {
                        on_action(CanvasAction::SelectionScroll(None), window, cx);
                        cx.stop_propagation();
                    }
                }
            }
        });
    }

    // 4. PinchEvent: щипок двумя пальцами для плавной ступенчатой смены кегля (`9..28dp`).
    {
        let hitbox = hitbox.clone();
        let cache_arc = cache_arc.clone();
        let on_action = on_action.clone();
        window.on_mouse_event(move |ev: &PinchEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                return;
            }
            match ev.phase {
                TouchPhase::Started => {
                    if let Ok(mut cache) = cache_arc.lock() {
                        cache.pinch_scale = 1.0;
                    }
                    cx.stop_propagation();
                }
                TouchPhase::Moved => {
                    let mut step_delta = 0.0_f32;
                    if let Ok(mut cache) = cache_arc.lock() {
                        cache.pinch_scale = (cache.pinch_scale * (1.0 + ev.delta)).clamp(0.5, 2.0);
                        if cache.pinch_scale >= 1.08 {
                            step_delta = 1.0;
                            cache.pinch_scale = 1.0;
                        } else if cache.pinch_scale <= 0.92 {
                            step_delta = -1.0;
                            cache.pinch_scale = 1.0;
                        }
                    }
                    cx.stop_propagation();
                    if step_delta != 0.0 {
                        on_action(CanvasAction::StepFontSize(step_delta), window, cx);
                    }
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    if let Ok(mut cache) = cache_arc.lock() {
                        cache.pinch_scale = 1.0;
                    }
                    cx.stop_propagation();
                }
            }
        });
    }

    // 5. Нажатия мыши и тапы. Программе с мышью они уходят как есть, с Shift — нет:
    // так текст можно выделить и в ней.
    {
        let hitbox = hitbox.clone();
        let session_arc = session_arc.clone();
        let cache_arc = cache_arc.clone();
        let on_action = on_action.clone();
        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                return;
            }
            let Some(button) = report_button(ev.button) else { return };
            let mouse = !window.last_input_was_touch();
            let (idx, row, col) = cache_arc.lock().unwrap().point_to_cell(ev.position, rows, cols);
            let mut reported = false;
            let mut selected = false;
            if let Some(target) = session_arc.lock().unwrap().as_mut() {
                target.with_active_session(|session| {
                    if session.mouse_reporting_active() && !ev.modifiers.shift {
                        let kind = MouseReportKind::Down(button);
                        reported = session.report_mouse(kind, report_mods(&ev.modifiers), row, col);
                    } else if button == 0 && ev.click_count == 2 {
                        session.select_word_at(idx);
                        selected = true;
                    } else if button == 0 && mouse && ev.click_count >= 3 {
                        session.select_line_at(idx);
                        selected = true;
                    }
                });
            }
            {
                let mut cache = cache_arc.lock().unwrap();
                if reported {
                    cache.mouse_reported |= 1 << button;
                    cache.mouse_cell = Some((row, col));
                } else if button == 0 && mouse {
                    cache.mouse_select = if selected { MouseSelect::Selecting } else { MouseSelect::Pressed(idx) };
                }
                if button == 0 && !mouse {
                    cache.radial.tapped(std::time::Instant::now());
                }
            }
            if !reported && button != 0 {
                let action = if button == 2 { CanvasAction::CopyOrPaste } else { CanvasAction::Paste };
                on_action(action, window, cx);
            } else if selected {
                if !mouse {
                    on_action(CanvasAction::HapticLongPress, window, cx);
                }
                on_action(CanvasAction::Repaint, window, cx);
            }
            if reported || selected || button != 0 {
                cx.stop_propagation();
            }
        });
    }

    {
        let hitbox = hitbox.clone();
        let session_arc = session_arc.clone();
        let cache_arc = cache_arc.clone();
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let (held, select, (idx, row, col)) = {
                let cache = cache_arc.lock().unwrap();
                (cache.mouse_reported, cache.mouse_select, cache.point_to_cell(ev.position, rows, cols))
            };
            if select != MouseSelect::Off && ev.dragging() {
                if let MouseSelect::Pressed(from) = select {
                    if from == idx {
                        return;
                    }
                    cache_arc.lock().unwrap().mouse_select = MouseSelect::Selecting;
                    if let Some(target) = session_arc.lock().unwrap().as_mut() {
                        target.with_active_session(|session| session.select_from(from));
                    }
                }
                return move_selection(ev.position, (0., 0.), window, cx);
            }
            if held == 0 && (ev.pressed_button.is_some() || !hitbox.is_hovered(window)) {
                return;
            }
            if cache_arc.lock().unwrap().mouse_cell.replace((row, col)) == Some((row, col)) {
                return;
            }
            let kind = match held {
                0 => MouseReportKind::Hover,
                _ => MouseReportKind::Drag(held.trailing_zeros() as u8),
            };
            if let Some(target) = session_arc.lock().unwrap().as_mut() {
                target.with_active_session(|session| {
                    session.report_mouse(kind, report_mods(&ev.modifiers), row, col);
                });
            }
        });
    }

    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let Some(button) = report_button(ev.button) else { return };
        let (reported, select, (_, row, col)) = {
            let mut cache = cache_arc.lock().unwrap();
            let reported = cache.mouse_reported & (1 << button) != 0;
            cache.mouse_reported &= !(1 << button);
            let select = match button {
                0 => std::mem::replace(&mut cache.mouse_select, MouseSelect::Off),
                _ => MouseSelect::Off,
            };
            (reported, select, cache.point_to_cell(ev.position, rows, cols))
        };
        if reported {
            if let Some(target) = session_arc.lock().unwrap().as_mut() {
                target.with_active_session(|session| {
                    session.report_mouse(MouseReportKind::Up(button), report_mods(&ev.modifiers), row, col);
                });
            }
            // Программа с мышью забирает касание себе, но без клавиатуры в ней ничего не набрать.
            if button == 0 && window.last_input_was_touch() && hitbox.is_hovered(window) {
                on_action(CanvasAction::ShowIme, window, cx);
            }
            return cx.stop_propagation();
        }
        if select == MouseSelect::Selecting {
            on_action(CanvasAction::SelectionScroll(None), window, cx);
            return cx.stop_propagation();
        }
        if button != 0 || !hitbox.is_hovered(window) || ev.click_count == 2 {
            return;
        }
        handle_single_tap(ev.position, rows, cols, &session_arc, &cache_arc, &on_action, window, cx);
        cx.stop_propagation();
    });
}

#[allow(clippy::too_many_arguments)]
fn handle_single_tap(
    position: Point<Pixels>,
    rows: u16,
    cols: u16,
    session_arc: &Arc<Mutex<Option<SessionSnapshotTarget>>>,
    cache_arc: &Arc<Mutex<RendererCache>>,
    on_action: &Rc<dyn Fn(CanvasAction, &mut Window, &mut gpui::App)>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let idx = cache_arc
        .lock()
        .map(|c| c.point_to_cell(position, rows, cols).0)
        .unwrap_or(0);

    let mut cleared_selection = false;
    let mut tapped_url: Option<String> = None;

    if let Ok(mut s_guard) = session_arc.lock() {
        if let Some(target) = s_guard.as_mut() {
            target.with_active_session(|session| {
                if session.selection.take().is_some() {
                    cleared_selection = true;
                } else {
                    tapped_url = session.url_at_cell(idx);
                }
            });
        }
    }

    if cleared_selection {
        on_action(CanvasAction::Repaint, window, cx);
    } else if let Some(url) = tapped_url {
        on_action(CanvasAction::OpenUrlPrompt(url), window, cx);
    } else {
        on_action(CanvasAction::ShowIme, window, cx);
    }
}

#[inline]
fn single_box_or_block_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let ch = chars.next()?;
    if chars.next().is_none() && matches!(ch, '\u{2500}'..='\u{259F}' | '⏴'..='⏷') {
        Some(ch)
    } else {
        None
    }
}

/// Углы треугольника `⏴⏵⏶⏷` в клетке `w`×`h`: таких знаков нет ни в одном шрифте Android.
fn triangle(ch: char, w: f32, h: f32) -> Option<[(f32, f32); 3]> {
    let (cx, cy, a) = (w * 0.5, h * 0.5, w.min(h) * 0.42);
    Some(match ch {
        '⏴' => [(cx + a, cy - a), (cx + a, cy + a), (cx - a, cy)],
        '⏵' => [(cx - a, cy - a), (cx + a, cy), (cx - a, cy + a)],
        '⏶' => [(cx - a, cy + a), (cx, cy - a), (cx + a, cy + a)],
        '⏷' => [(cx - a, cy - a), (cx + a, cy - a), (cx, cy + a)],
        _ => return None,
    })
}

/// Бесшовная отрисовка рамок `U+2500..=U+257F` и блоков `U+2580..=U+259F` прямоугольниками GPUI.
fn paint_box_or_block(
    window: &mut Window,
    ch_code: char,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: Hsla,
) -> bool {
    if let Some(corners) = triangle(ch_code, w, h) {
        let mut path = PathBuilder::fill();
        path.add_polygon(&corners.map(|(dx, dy)| point(px(x + dx), px(y + dy))), true);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
        return true;
    }

    let q = |window: &mut Window, rx: f32, ry: f32, rw: f32, rh: f32, c: Hsla| {
        if rw > 0.0 && rh > 0.0 {
            window.paint_quad(fill(Bounds::new(point(px(rx), px(ry)), size(px(rw), px(rh))), c));
        }
    };

    // Блочные элементы U+2580..=U+259F.
    let code = ch_code as u32;
    if (0x2580..=0x259F).contains(&code) {
        match code {
            0x2580 => q(window, x, y, w + 0.25, h * 0.5, color),
            0x2581..=0x2588 => {
                let frac = (code - 0x2580) as f32 / 8.0;
                let bh = h * frac;
                q(window, x, y + h - bh, w + 0.25, bh + 0.25, color);
            }
            0x2589..=0x258F => {
                let eighths = 8 - (code - 0x2588);
                let bw = w * (eighths as f32 / 8.0);
                q(window, x, y, bw, h + 0.25, color);
            }
            0x2590 => q(window, x + w * 0.5, y, w * 0.5 + 0.25, h + 0.25, color),
            0x2591..=0x2593 => {
                let mut shaded = color;
                shaded.a *= match code {
                    0x2591 => 0.25,
                    0x2592 => 0.50,
                    _ => 0.75,
                };
                q(window, x, y, w + 0.25, h + 0.25, shaded);
            }
            0x2594 => q(window, x, y, w + 0.25, h / 8.0, color),
            0x2595 => q(window, x + w * 7.0 / 8.0, y, w / 8.0 + 0.25, h + 0.25, color),
            0x2596..=0x259F => {
                // Маска квадрантов: бит 0 = UL, бит 1 = UR, бит 2 = LL, бит 3 = LR.
                const QUADS: [u8; 10] = [
                    0b0100, // 2596 ▖ LL
                    0b1000, // 2597 ▗ LR
                    0b0001, // 2598 ▘ UL
                    0b1101, // 2599 ▙ UL+LL+LR
                    0b1001, // 259A ▚ UL+LR
                    0b0111, // 259B ▛ UL+UR+LL
                    0b1011, // 259C ▜ UL+UR+LR
                    0b0010, // 259D ▝ UR
                    0b0110, // 259E ▞ UR+LL
                    0b1110, // 259F ▟ UR+LL+LR
                ];
                let mask = QUADS[(code - 0x2596) as usize];
                let hw = w * 0.5;
                let hh = h * 0.5;
                if mask & 0b0001 != 0 {
                    q(window, x, y, hw + 0.2, hh + 0.2, color);
                }
                if mask & 0b0010 != 0 {
                    q(window, x + hw, y, hw + 0.25, hh + 0.2, color);
                }
                if mask & 0b0100 != 0 {
                    q(window, x, y + hh, hw + 0.2, hh + 0.25, color);
                }
                if mask & 0b1000 != 0 {
                    q(window, x + hw, y + hh, hw + 0.25, hh + 0.25, color);
                }
            }
            _ => return false,
        }
        return true;
    }

    // Линии рамок U+2500..=U+257F: веса лучей `(left, right, up, down)`: 0 = нет, 1 = тонкая, 2 = жирная, 3 = двойная.
    let Some((l, r, u, d)) = box_drawing_arms(ch_code) else {
        return false;
    };

    let light = (w.min(h) * 0.11).clamp(1.1, 2.0);
    let heavy = (light * 1.9).max(2.2);
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let gap = (light * 1.1).max(1.4);

    let stroke_for = |weight: u8| match weight {
        1 | 3 => light,
        2 => heavy,
        _ => 0.0,
    };

    // Горизонтальные лучи
    for (dir_is_left, weight) in [(true, l), (false, r)] {
        if weight == 0 {
            continue;
        }
        let s = stroke_for(weight);
        let sx = if dir_is_left { x } else { cx - s * 0.5 };
        let ex = if dir_is_left { cx + s * 0.5 } else { x + w + 0.25 };
        if weight == 3 {
            q(window, sx, cy - gap - s * 0.5, ex - sx, s, color);
            q(window, sx, cy + gap - s * 0.5, ex - sx, s, color);
        } else {
            q(window, sx, cy - s * 0.5, ex - sx, s, color);
        }
    }

    // Вертикальные лучи
    for (dir_is_up, weight) in [(true, u), (false, d)] {
        if weight == 0 {
            continue;
        }
        let s = stroke_for(weight);
        let sy = if dir_is_up { y } else { cy - s * 0.5 };
        let ey = if dir_is_up { cy + s * 0.5 } else { y + h + 0.25 };
        if weight == 3 {
            q(window, cx - gap - s * 0.5, sy, s, ey - sy, color);
            q(window, cx + gap - s * 0.5, sy, s, ey - sy, color);
        } else {
            q(window, cx - s * 0.5, sy, s, ey - sy, color);
        }
    }

    true
}

/// Возвращает веса лучей `(left, right, up, down)` для символов рамок `U+2500..=U+257F`.
pub fn box_drawing_arms(ch: char) -> Option<(u8, u8, u8, u8)> {
    Some(match ch {
        '─' | '╌' | '┄' | '┈' => (1, 1, 0, 0),
        '━' | '╍' | '┅' | '┉' => (2, 2, 0, 0),
        '│' | '╎' | '┆' | '┊' => (0, 0, 1, 1),
        '┃' | '╏' | '┇' | '┋' => (0, 0, 2, 2),
        '┌' | '╭' => (0, 1, 0, 1),
        '┍' => (0, 2, 0, 1),
        '┎' => (0, 1, 0, 2),
        '┏' => (0, 2, 0, 2),
        '┐' | '╮' => (1, 0, 0, 1),
        '┑' => (2, 0, 0, 1),
        '┒' => (1, 0, 0, 2),
        '┓' => (2, 0, 0, 2),
        '└' | '╰' => (0, 1, 1, 0),
        '┕' => (0, 2, 1, 0),
        '┖' => (0, 1, 2, 0),
        '┗' => (0, 2, 2, 0),
        '┘' | '╯' => (1, 0, 1, 0),
        '┙' => (2, 0, 1, 0),
        '┚' => (1, 0, 2, 0),
        '┛' => (2, 0, 2, 0),
        '├' => (0, 1, 1, 1),
        '┝' => (0, 2, 1, 1),
        '┞' => (0, 1, 2, 1),
        '┟' => (0, 1, 1, 2),
        '┠' => (0, 1, 2, 2),
        '┡' => (0, 2, 2, 1),
        '┢' => (0, 2, 1, 2),
        '┣' => (0, 2, 2, 2),
        '┤' => (1, 0, 1, 1),
        '┥' => (2, 0, 1, 1),
        '┦' => (1, 0, 2, 1),
        '┧' => (1, 0, 1, 2),
        '┨' => (1, 0, 2, 2),
        '┩' => (2, 0, 2, 1),
        '┪' => (2, 0, 1, 2),
        '┫' => (2, 0, 2, 2),
        '┬' => (1, 1, 0, 1),
        '┭' => (2, 1, 0, 1),
        '┮' => (1, 2, 0, 1),
        '┯' => (2, 2, 0, 1),
        '┰' => (1, 1, 0, 2),
        '┱' => (2, 1, 0, 2),
        '┲' => (1, 2, 0, 2),
        '┳' => (2, 2, 0, 2),
        '┴' => (1, 1, 1, 0),
        '┵' => (2, 1, 1, 0),
        '┶' => (1, 2, 1, 0),
        '┷' => (2, 2, 1, 0),
        '┸' => (1, 1, 2, 0),
        '┹' => (2, 1, 2, 0),
        '┺' => (1, 2, 2, 0),
        '┻' => (2, 2, 2, 0),
        '┼' => (1, 1, 1, 1),
        '╀' => (1, 1, 2, 1),
        '╁' => (1, 1, 1, 2),
        '╂' => (1, 1, 2, 2),
        '╃' => (2, 1, 2, 1),
        '╄' => (1, 2, 2, 1),
        '╅' => (2, 1, 1, 2),
        '╆' => (1, 2, 1, 2),
        '╇' => (2, 2, 2, 1),
        '╈' => (2, 2, 1, 2),
        '╉' => (2, 1, 2, 2),
        '╊' => (1, 2, 2, 2),
        '╋' => (2, 2, 2, 2),
        '═' => (3, 3, 0, 0),
        '║' => (0, 0, 3, 3),
        '╒' => (0, 3, 0, 1),
        '╓' => (0, 1, 0, 3),
        '╔' => (0, 3, 0, 3),
        '╕' => (3, 0, 0, 1),
        '╖' => (1, 0, 0, 3),
        '╗' => (3, 0, 0, 3),
        '╘' => (0, 3, 1, 0),
        '╙' => (0, 1, 3, 0),
        '╚' => (0, 3, 3, 0),
        '╛' => (3, 0, 1, 0),
        '╜' => (1, 0, 3, 0),
        '╝' => (3, 0, 3, 0),
        '╞' => (0, 3, 1, 1),
        '╟' => (0, 1, 3, 3),
        '╠' => (0, 3, 3, 3),
        '╡' => (3, 0, 1, 1),
        '╢' => (1, 0, 3, 3),
        '╣' => (3, 0, 3, 3),
        '╤' => (3, 3, 0, 1),
        '╥' => (1, 1, 0, 3),
        '╦' => (3, 3, 0, 3),
        '╧' => (3, 3, 1, 0),
        '╨' => (1, 1, 3, 0),
        '╩' => (3, 3, 3, 0),
        '╪' => (3, 3, 1, 1),
        '╫' => (1, 1, 3, 3),
        '╬' => (3, 3, 3, 3),
        '╴' => (1, 0, 0, 0),
        '╵' => (0, 0, 1, 0),
        '╶' => (0, 1, 0, 0),
        '╷' => (0, 0, 0, 1),
        '╸' => (2, 0, 0, 0),
        '╹' => (0, 0, 2, 0),
        '╺' => (0, 2, 0, 0),
        '╻' => (0, 0, 0, 2),
        '╼' => (1, 2, 0, 0),
        '╽' => (0, 0, 1, 2),
        '╾' => (2, 1, 0, 0),
        '╿' => (0, 0, 2, 1),
        _ => return None,
    })
}

/// Безопасный разбор таблицы `name` (nameID `16` / `1`) из TrueType/OpenType файла без внешних крейтов.
pub fn extract_ttf_family_name(data: &[u8]) -> Option<String> {
    if data.len() < 12 {
        return None;
    }
    let read_u16 = |off: usize| -> Option<u16> {
        Some(u16::from_be_bytes(data.get(off..off + 2)?.try_into().ok()?))
    };
    let read_u32 = |off: usize| -> Option<u32> {
        Some(u32::from_be_bytes(data.get(off..off + 4)?.try_into().ok()?))
    };

    let num_tables = read_u16(4)? as usize;
    let mut name_offset = None;
    let mut name_length = 0usize;

    for i in 0..num_tables {
        let rec = 12 + i * 16;
        let tag = data.get(rec..rec + 4)?;
        if tag == b"name" {
            name_offset = Some(read_u32(rec + 8)? as usize);
            name_length = read_u32(rec + 12)? as usize;
            break;
        }
    }

    let base = name_offset?;
    if base.checked_add(name_length)? > data.len() || name_length < 6 {
        return None;
    }
    let count = read_u16(base + 2)? as usize;
    let str_storage = base.checked_add(read_u16(base + 4)? as usize)?;

    let mut fallback_id1: Option<String> = None;

    for i in 0..count {
        let rec = base + 6 + i * 12;
        if rec + 12 > base + name_length {
            break;
        }
        let platform_id = read_u16(rec)?;
        let name_id = read_u16(rec + 6)?;
        if name_id != 1 && name_id != 16 {
            continue;
        }
        let len = read_u16(rec + 8)? as usize;
        let off = read_u16(rec + 10)? as usize;
        let start = str_storage.checked_add(off)?;
        let end = start.checked_add(len)?;
        let raw = data.get(start..end)?;

        let decoded = match platform_id {
            0 | 3 if len % 2 == 0 => {
                let utf16: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                    .collect();
                String::from_utf16(&utf16).ok()
            }
            1 => Some(String::from_utf8_lossy(raw).into_owned()),
            _ => None,
        };

        if let Some(name) = decoded.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            if name_id == 16 {
                return Some(name);
            }
            if fallback_id1.is_none() {
                fallback_id1 = Some(name);
            }
        }
    }
    fallback_id1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Значки Claude Code и эмодзи берутся из системных шрифтов и рисуются, а не квадратиком.
    /// С `GLYPHS_PNG=файл` сохраняет их картинкой.
    #[test]
    fn symbols_and_emoji_have_pictures() {
        use gpui::{PlatformTextSystem, RenderGlyphParams};
        let text = gpui_wgpu::CosmicTextSystem::new("Roboto");
        text.add_fonts(gpui_mobile::android::platform::system_fonts().iter().map(|f| Cow::Borrowed(*f)).collect())
            .unwrap();
        let font_id = text.font_id(&font(DEFAULT_MONO_FAMILY)).unwrap();
        let colored = "👋🦀✅🎉😀🚀🌈🔥❤⏺⏸⏩🇺🇦";
        let sample = format!("❯✻✢✳✶✽✔✗☐☒⚠●⎿…→{colored}");
        let mut picture = tiny_skia::Pixmap::new(2400, 80).unwrap();
        picture.fill(tiny_skia::Color::from_rgba8(30, 30, 40, 255));
        let mut left = 4;
        for sign in unicode_segments(&sample) {
            let line = text.layout_line(&sign, px(16.0), &[gpui::FontRun { len: sign.len(), font_id }]);
            assert!(!line.runs.is_empty(), "{sign}");
            for run in &line.runs {
                for glyph in &run.glyphs {
                    assert_ne!(glyph.id.0, 0, "{sign} is not in the fonts");
                    let params = RenderGlyphParams {
                        font_id: run.font_id,
                        glyph_id: glyph.id,
                        font_size: px(16.0),
                        subpixel_variant: Default::default(),
                        scale_factor: 3.0,
                        is_emoji: glyph.is_emoji,
                        subpixel_rendering: false,
                        dilation: Default::default(),
                    };
                    let bounds = text.glyph_raster_bounds(&params).unwrap();
                    let (size, data) = text.rasterize_glyph(&params, bounds).unwrap();
                    let (w, h) = (size.width.0 as usize, size.height.0 as usize);
                    assert!(data.iter().any(|&b| b > 0), "{sign} is empty");
                    if "✳✔⚠".contains(&*sign) {
                        assert!(!glyph.is_emoji, "{sign} is wider than its cell");
                    }
                    if sign.chars().next().is_some_and(|c| c > '\u{ffff}') {
                        assert!(glyph.is_emoji, "{sign}");
                        assert!(data.chunks_exact(4).any(|p| p[3] > 200 && (p[0] != p[1] || p[1] != p[2])), "{sign} is gray");
                    }
                    println!("{sign} шрифт {} {w}x{h} шаг {:?}", run.font_id.0, line.width);
                    for (i, pixel) in data.chunks_exact(if glyph.is_emoji { 4 } else { 1 }).enumerate() {
                        let (x, y) = (left + i % w, (60 + bounds.origin.y.0) as usize + i / w);
                        let (rgb, a) = match pixel {
                            [b, g, r, a] => ([*r, *g, *b], *a),
                            _ => ([255; 3], pixel[0]),
                        };
                        let Some(at) = picture.pixels_mut().get_mut(y * 2400 + x) else { continue };
                        let mix = |new: u8, old: u8| ((u32::from(new) * u32::from(a) + u32::from(old) * (255 - u32::from(a))) / 255) as u8;
                        *at = tiny_skia::PremultipliedColorU8::from_rgba(
                            mix(rgb[0], at.red()), mix(rgb[1], at.green()), mix(rgb[2], at.blue()), 255,
                        ).unwrap();
                    }
                    left += w + 8;
                }
            }
        }
        if let Ok(file) = std::env::var("GLYPHS_PNG") {
            picture.save_png(file).unwrap();
        }
    }

    /// Флаг состоит из двух букв, остальные знаки из одной.
    fn unicode_segments(text: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let flag = |c: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c);
        for c in text.chars() {
            match out.last_mut().filter(|s| flag(c) && s.chars().count() == 1 && s.chars().all(flag)) {
                Some(last) => last.push(c),
                None => out.push(c.into()),
            }
        }
        out
    }

    #[test]
    fn triangles_missing_in_fonts_stay_in_their_cell() {
        for ch in '⏴'..='⏷' {
            assert_eq!(single_box_or_block_char(&ch.to_string()), Some(ch));
            let corners = triangle(ch, 10.0, 20.0).unwrap();
            assert!(corners.iter().all(|&(x, y)| (0.0..=10.0).contains(&x) && (0.0..=20.0).contains(&y)));
        }
        assert_eq!(triangle('─', 10.0, 20.0), None);
    }

    #[test]
    fn suggestion_keeps_the_letter_under_the_cursor() {
        assert_eq!(ghost_text("ir", 10, true), ("ir".into(), 1));
        assert_eq!(ghost_text("ir", 10, false), ("ir".into(), 0));
        assert_eq!(ghost_text("їжак", 2, true), ("їж".into(), 2));
        assert_eq!(ghost_text("ir", 0, true), (String::new(), 0));
    }

    #[test]
    fn bold_ansi_maps_to_bright_and_box_arms_cover_double_and_rounded() {
        let mut p = vt100::Parser::new(4, 10, 0);
        p.process(b"\x1b[1;31mX");
        let cell = p.screen().cell(0, 0).expect("cell 0,0");
        let pal = ColorPalette::default_dark();
        let (fg, bg) = resolve_cell_colors(cell, &pal, false, false);
        assert_eq!(fg, pal.ansi[9], "bold ANSI 1 must use bright red ANSI 9");
        assert_eq!(bg, pal.bg);

        assert_eq!(box_drawing_arms('╭'), Some((0, 1, 0, 1)));
        assert_eq!(box_drawing_arms('╬'), Some((3, 3, 3, 3)));
        assert_eq!(box_drawing_arms('A'), None);
    }

    #[test]
    fn selection_contrast_and_controls_stay_inside_the_grid() {
        let mut p = vt100::Parser::new(2, 8, 0);
        p.process(b"a");
        let cell = p.screen().cell(0, 0).unwrap();
        let mut palette = ColorPalette::default_dark();
        assert_eq!(resolve_cell_colors(cell, &palette, true, false).0, 0xffffff);
        palette.bg = 0xffffff;
        assert_eq!(resolve_cell_colors(cell, &palette, true, false).0, 0x101216);
        for (idx, start) in [(0, true), (15, false)] {
            let (_, _, x, y) = selection_handle_geometry(83., 134., 2, 8, 8., 20., idx, start);
            assert!(x - 9. >= 83. && x + 9. <= 147.);
            assert!(y - 9. >= 134. && y + 9. <= 174.);
        }
    }

    #[test]
    fn ttf_family_extractor_reads_utf16be_name_record() {
        // Минимальный синтетический SFNT с одной таблицей `name` и UTF-16BE записью `JetBrains Mono`.
        let family_utf16: Vec<u8> = "JetBrains Mono"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        let mut buf = Vec::new();
        buf.extend_from_slice(&[0x00, 0x01, 0x00, 0x00]); // sfntVersion
        buf.extend_from_slice(&1u16.to_be_bytes()); // numTables = 1
        buf.extend_from_slice(&[0; 6]);
        // Table record (16 bytes): tag="name", checksum=0, offset=28, length=18 + family_utf16.len()
        let name_len = (18 + family_utf16.len()) as u32;
        buf.extend_from_slice(b"name");
        buf.extend_from_slice(&0u32.to_be_bytes());
        buf.extend_from_slice(&28u32.to_be_bytes());
        buf.extend_from_slice(&name_len.to_be_bytes());
        // `name` header: format=0, count=1, stringOffset=18
        buf.extend_from_slice(&0u16.to_be_bytes());
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&18u16.to_be_bytes());
        // NameRecord: platformID=3 (Windows), encoding=1, lang=0x0409, nameID=1, length, offset=0
        buf.extend_from_slice(&3u16.to_be_bytes());
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&0x0409u16.to_be_bytes());
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&(family_utf16.len() as u16).to_be_bytes());
        buf.extend_from_slice(&0u16.to_be_bytes());
        buf.extend_from_slice(&family_utf16);

        assert_eq!(
            extract_ttf_family_name(&buf).as_deref(),
            Some("JetBrains Mono")
        );
    }
}

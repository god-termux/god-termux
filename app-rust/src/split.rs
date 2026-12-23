//! Бинарное дерево сплит-панелей (`SplitNode`) и менеджер панелей (`PaneManager`).
//!
//! Порт `com.termux.mod.split.{SplitNode, SplitLayout, PaneManager}` из Java-версии `god-termux`:
//! - до 4 одновременно видимых терминальных панелей;
//! - инварианты: одна сессия живёт не более чем в одной панели, ровно одна панель в фокусе;
//! - перетаскивание разделителей (`8dp` полоса, `24dp` зона касания, `min 48dp` на панель);
//! - drag & drop заголовка панели для перестыковки (5 зон: Left/Right/Top/Bottom/Center swap).

use crate::config::{parse_relaxed_json, JsonValue};

pub const MAX_PANES: usize = 4;
pub const MIN_RATIO: f32 = 0.15;
pub const MAX_RATIO: f32 = 0.85;
pub const DIVIDER_DP: f32 = 8.0;
pub const TOUCH_ZONE_DP: f32 = 24.0;
pub const MIN_PANE_DP: f32 = 48.0;
pub const PANE_BORDER_DP: f32 = 2.0;
pub const HEADER_HEIGHT_DP: f32 = 28.0;
// Header, frame, vertical padding and two 19dp terminal rows.
const MIN_PANE_HEIGHT_DP: f32 = HEADER_HEIGHT_DP + 2. * PANE_BORDER_DP + 2. + 38.;

/// Цвета рамок и маркеров панелей (1-в-1 с `PaneManager.PANE_COLORS` в Java).
pub const PANE_COLORS: [u32; 4] = [0x4FC3F7, 0x81C784, 0xFFB74D, 0xBA68C8];

/// Ориентация ветви дерева сплитов.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SplitOrientation {
    /// Панели рядом по горизонтали (`a | b`), разделитель — вертикальная полоса.
    Horizontal = 0,
    /// Панели друг над другом (`a / b`), разделитель — горизонтальная полоса.
    Vertical = 1,
}

/// Зона сброса при перетаскивании панели на другую панель.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropZone {
    Left = 0,
    Right = 1,
    Top = 2,
    Bottom = 3,
    Center = 4,
}

/// Направление перехода к соседней панели (Ctrl+Alt+стрелки).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneDir {
    Right = 0,
    Left = 1,
    Down = 2,
    Up = 3,
    Any = -1,
}

/// Прямоугольник в логических пикселях относительно контейнера `SplitLayout`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl SplitRect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self {
            x,
            y,
            w: w.max(0.0),
            h: h.max(0.0),
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn center_x(&self) -> f32 {
        self.x + self.w * 0.5
    }

    pub fn center_y(&self) -> f32 {
        self.y + self.h * 0.5
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self::new(
            self.x + dx,
            self.y + dy,
            (self.w - dx * 2.0).max(0.0),
            (self.h - dy * 2.0).max(0.0),
        )
    }

    /// Область предпросмотра для зоны сброса внутри этой панели.
    pub fn drop_preview(&self, zone: DropZone) -> Self {
        match zone {
            DropZone::Left => Self::new(self.x, self.y, self.w * 0.5, self.h),
            DropZone::Right => Self::new(self.x + self.w * 0.5, self.y, self.w * 0.5, self.h),
            DropZone::Top => Self::new(self.x, self.y, self.w, self.h * 0.5),
            DropZone::Bottom => Self::new(self.x, self.y + self.h * 0.5, self.w, self.h * 0.5),
            DropZone::Center => *self,
        }
    }
}

/// Вычисленный прямоугольник листа (панели).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneLayoutRect {
    pub pane_id: u32,
    pub rect: SplitRect,
}

/// Вычисленный разделитель между двумя поддеревьями.
#[derive(Clone, Debug, PartialEq)]
pub struct DividerLayout {
    /// Путь от корня дерева до ветви (`false` = `a`, `true` = `b`).
    pub path: Vec<bool>,
    pub region: SplitRect,
    pub gap: SplitRect,
    pub orientation: SplitOrientation,
    // Extra space required by nested branches on each side of the gap.
    min_first: f32,
    min_second: f32,
}

impl DividerLayout {
    /// Попадает ли точка (в координатах контейнера) в расширенную 24dp зону касания разделителя.
    pub fn hit_test(&self, x: f32, y: f32) -> bool {
        let expand = ((TOUCH_ZONE_DP - DIVIDER_DP) * 0.5).max(0.0);
        let zone = match self.orientation {
            SplitOrientation::Horizontal => self.gap.inset(-expand, 0.0),
            SplitOrientation::Vertical => self.gap.inset(0.0, -expand),
        };
        zone.contains(x, y)
    }

    /// Вычисляет новый `ratio` ветви при перетаскивании в точку `(x, y)` контейнера.
    pub fn ratio_for_point(&self, x: f32, y: f32) -> Option<f32> {
        let horizontal = self.orientation == SplitOrientation::Horizontal;
        let size = (if horizontal { self.region.w } else { self.region.h }) - DIVIDER_DP;
        if size <= 0.0 {
            return None;
        }
        let pos = if horizontal {
            x - self.region.x
        } else {
            y - self.region.y
        };
        let raw = (pos - DIVIDER_DP * 0.5) / size;
        let min_frac = MIN_RATIO.max(self.min_first / size);
        let max_frac = MAX_RATIO.min(1.0 - self.min_second / size);
        if min_frac > max_frac {
            return None;
        }
        Some(raw.clamp(min_frac, max_frac))
    }
}

/// Узел бинарного дерева сплитов.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SplitNode {
    Leaf(u32),
    Branch {
        orientation: SplitOrientation,
        ratio: f32,
        a: Box<SplitNode>,
        b: Box<SplitNode>,
    },
}

impl SplitNode {
    pub fn leaf(pane_id: u32) -> Self {
        Self::Leaf(pane_id)
    }

    pub fn branch(orientation: SplitOrientation, a: SplitNode, b: SplitNode) -> Self {
        let mut node = Self::Branch {
            orientation,
            ratio: 0.5,
            a: Box::new(a),
            b: Box::new(b),
        };
        node.clamp_ratios();
        node
    }

    pub fn is_leaf(&self) -> bool {
        matches!(self, Self::Leaf(_))
    }

    /// То же дерево с другими номерами в листьях.
    pub fn map_leaves(&self, f: &dyn Fn(u32) -> Option<u32>) -> Option<Self> {
        Some(match self {
            Self::Leaf(id) => Self::Leaf(f(*id)?),
            Self::Branch { orientation, ratio, a, b } => Self::Branch {
                orientation: *orientation,
                ratio: *ratio,
                a: a.map_leaves(f)?.into(),
                b: b.map_leaves(f)?.into(),
            },
        })
    }

    pub fn leaf_count(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Branch { a, b, .. } => a.leaf_count() + b.leaf_count(),
        }
    }

    /// Идентификаторы панелей в порядке обхода (`a` перед `b`).
    pub fn leaf_ids(&self) -> Vec<u32> {
        let mut out = Vec::with_capacity(MAX_PANES);
        self.collect_leaf_ids(&mut out);
        out
    }

    fn collect_leaf_ids(&self, out: &mut Vec<u32>) {
        match self {
            Self::Leaf(id) => out.push(*id),
            Self::Branch { a, b, .. } => {
                a.collect_leaf_ids(out);
                b.collect_leaf_ids(out);
            }
        }
    }

    pub fn contains_leaf(&self, pane_id: u32) -> bool {
        match self {
            Self::Leaf(id) => *id == pane_id,
            Self::Branch { a, b, .. } => a.contains_leaf(pane_id) || b.contains_leaf(pane_id),
        }
    }

    fn find_leaf_mut(&mut self, pane_id: u32) -> Option<&mut SplitNode> {
        match self {
            Self::Leaf(id) => {
                if *id == pane_id {
                    Some(self)
                } else {
                    None
                }
            }
            Self::Branch { a, b, .. } => a
                .find_leaf_mut(pane_id)
                .or_else(|| b.find_leaf_mut(pane_id)),
        }
    }

    /// Разделяет лист `pane_id` на ветвь с новым листом `new_pane_id`.
    pub fn split(
        &mut self,
        pane_id: u32,
        orientation: SplitOrientation,
        new_pane_id: u32,
        max_leaves: usize,
    ) -> bool {
        if self.leaf_count() >= max_leaves {
            return false;
        }
        let Some(target) = self.find_leaf_mut(pane_id) else {
            return false;
        };
        *target = Self::Branch {
            orientation,
            ratio: 0.5,
            a: Box::new(Self::Leaf(pane_id)),
            b: Box::new(Self::Leaf(new_pane_id)),
        };
        true
    }

    /// Закрывает лист `pane_id`: его сосед занимает его место.
    /// Возвращает первый `pane_id` замещающего поддерева, либо `None`, если это единственный лист.
    pub fn close(&mut self, pane_id: u32) -> Option<u32> {
        match self {
            Self::Leaf(_) => None,
            Self::Branch { a, b, .. } => {
                if matches!(**a, Self::Leaf(id) if id == pane_id) {
                    let sibling = std::mem::replace(b.as_mut(), Self::Leaf(0));
                    let first = sibling.leaf_ids().into_iter().next();
                    *self = sibling;
                    return first;
                }
                if matches!(**b, Self::Leaf(id) if id == pane_id) {
                    let sibling = std::mem::replace(a.as_mut(), Self::Leaf(0));
                    let first = sibling.leaf_ids().into_iter().next();
                    *self = sibling;
                    return first;
                }
                a.close(pane_id).or_else(|| b.close(pane_id))
            }
        }
    }

    /// Определяет зону сброса по относительным координатам `(0..1, 0..1)` внутри панели.
    pub fn zone_for(fx: f32, fy: f32) -> DropZone {
        if fx > 0.28 && fx < 0.72 && fy > 0.28 && fy < 0.72 {
            return DropZone::Center;
        }
        let left = fx;
        let right = 1.0 - fx;
        let top = fy;
        let bottom = 1.0 - fy;
        let min = left.min(right).min(top.min(bottom));
        if min == left {
            DropZone::Left
        } else if min == right {
            DropZone::Right
        } else if min == top {
            DropZone::Top
        } else {
            DropZone::Bottom
        }
    }

    /// Меняет местами два листа в дереве.
    pub fn swap_panes(&mut self, id1: u32, id2: u32) -> bool {
        if id1 == id2 || !self.contains_leaf(id1) || !self.contains_leaf(id2) {
            return false;
        }
        self.swap_walk(id1, id2);
        true
    }

    fn swap_walk(&mut self, id1: u32, id2: u32) {
        match self {
            Self::Leaf(id) => {
                if *id == id1 {
                    *id = id2;
                } else if *id == id2 {
                    *id = id1;
                }
            }
            Self::Branch { a, b, .. } => {
                a.swap_walk(id1, id2);
                b.swap_walk(id1, id2);
            }
        }
    }

    /// Перестыковывает лист `src_id` относительно `dst_id` в указанную зону.
    pub fn dock(&mut self, src_id: u32, dst_id: u32, zone: DropZone) -> bool {
        if src_id == dst_id || !self.contains_leaf(src_id) || !self.contains_leaf(dst_id) {
            return false;
        }
        if zone == DropZone::Center {
            return self.swap_panes(src_id, dst_id);
        }
        if self.close(src_id).is_none() {
            return false;
        }
        let Some(target) = self.find_leaf_mut(dst_id) else {
            return false;
        };
        let orientation = match zone {
            DropZone::Left | DropZone::Right => SplitOrientation::Horizontal,
            DropZone::Top | DropZone::Bottom | DropZone::Center => SplitOrientation::Vertical,
        };
        let src_first = matches!(zone, DropZone::Left | DropZone::Top);
        let old = Box::new(Self::Leaf(dst_id));
        let moved = Box::new(Self::Leaf(src_id));
        let (a, b) = if src_first { (moved, old) } else { (old, moved) };
        *target = Self::Branch {
            orientation,
            ratio: 0.5,
            a,
            b,
        };
        true
    }

    pub fn clamp_ratios(&mut self) {
        if let Self::Branch { ratio, a, b, .. } = self {
            *ratio = ratio.clamp(MIN_RATIO, MAX_RATIO);
            a.clamp_ratios();
            b.clamp_ratios();
        }
    }

    /// Устанавливает `ratio` для ветви по пути `path` (`false` = `a`, `true` = `b`).
    pub fn set_ratio_at_path(&mut self, path: &[bool], new_ratio: f32) -> bool {
        match (self, path.split_first()) {
            (Self::Branch { ratio, .. }, None) => {
                let clamped = new_ratio.clamp(MIN_RATIO, MAX_RATIO);
                if (*ratio - clamped).abs() > f32::EPSILON {
                    *ratio = clamped;
                    true
                } else {
                    false
                }
            }
            (Self::Branch { a, b, .. }, Some((go_b, rest))) => {
                if *go_b {
                    b.set_ratio_at_path(rest, new_ratio)
                } else {
                    a.set_ratio_at_path(rest, new_ratio)
                }
            }
            _ => false,
        }
    }

    // A split along this axis needs space for both children and its own gap.
    fn min_extent(&self, axis: SplitOrientation) -> f32 {
        match self {
            Self::Leaf(_) if axis == SplitOrientation::Vertical => MIN_PANE_HEIGHT_DP,
            Self::Leaf(_) => MIN_PANE_DP,
            Self::Branch { orientation, a, b, .. } => {
                let (left, right) = (a.min_extent(axis), b.min_extent(axis));
                if *orientation == axis {
                    left + DIVIDER_DP + right
                } else {
                    left.max(right)
                }
            }
        }
    }

    /// Раскладывает дерево в прямоугольники панелей и разделители.
    pub fn layout(&self, bounds: SplitRect) -> (Vec<PaneLayoutRect>, Vec<DividerLayout>) {
        let mut panes = Vec::with_capacity(MAX_PANES);
        let mut dividers = Vec::with_capacity(MAX_PANES);
        let mut path = Vec::with_capacity(4);
        self.layout_walk(bounds, &mut path, &mut panes, &mut dividers);
        (panes, dividers)
    }

    fn layout_walk(
        &self,
        rect: SplitRect,
        path: &mut Vec<bool>,
        panes: &mut Vec<PaneLayoutRect>,
        dividers: &mut Vec<DividerLayout>,
    ) {
        match self {
            Self::Leaf(pane_id) => {
                panes.push(PaneLayoutRect {
                    pane_id: *pane_id,
                    rect,
                });
            }
            Self::Branch {
                orientation,
                ratio,
                a,
                b,
            } => {
                let horizontal = *orientation == SplitOrientation::Horizontal;
                let size = if horizontal { rect.w } else { rect.h };
                let min_first = a.min_extent(*orientation);
                let min_second = b.min_extent(*orientation);
                // Keep both subtrees visible even when the IME leaves very little space.
                let gap_size = DIVIDER_DP.min(size / 3.0);
                let usable = size - gap_size;
                let first = if usable >= min_first + min_second {
                    (usable * *ratio).round().clamp(min_first, usable - min_second)
                } else {
                    usable * min_first / (min_first + min_second)
                };
                let (ra, gap, rb) = if horizontal {
                    let ra = SplitRect::new(rect.x, rect.y, first, rect.h);
                    let gap = SplitRect::new(rect.x + first, rect.y, gap_size, rect.h);
                    let rb = SplitRect::new(
                        rect.x + first + gap_size,
                        rect.y,
                        (rect.w - first - gap_size).max(0.0),
                        rect.h,
                    );
                    (ra, gap, rb)
                } else {
                    let ra = SplitRect::new(rect.x, rect.y, rect.w, first);
                    let gap = SplitRect::new(rect.x, rect.y + first, rect.w, gap_size);
                    let rb = SplitRect::new(
                        rect.x,
                        rect.y + first + gap_size,
                        rect.w,
                        (rect.h - first - gap_size).max(0.0),
                    );
                    (ra, gap, rb)
                };
                dividers.push(DividerLayout {
                    path: path.clone(),
                    region: rect,
                    gap,
                    orientation: *orientation,
                    min_first,
                    min_second,
                });
                path.push(false);
                a.layout_walk(ra, path, panes, dividers);
                path.pop();
                path.push(true);
                b.layout_walk(rb, path, panes, dividers);
                path.pop();
            }
        }
    }

    pub fn to_json_string(&self) -> String {
        match self {
            Self::Leaf(id) => format!(r#"{{"p":{id}}}"#),
            Self::Branch {
                orientation,
                ratio,
                a,
                b,
            } => {
                let o = *orientation as u8;
                format!(
                    r#"{{"o":{o},"r":{ratio:.4},"a":{},"b":{}}}"#,
                    a.to_json_string(),
                    b.to_json_string()
                )
            }
        }
    }

    pub fn from_json_value(v: &JsonValue) -> Result<Self, String> {
        let obj = v.as_object().ok_or_else(|| "split node must be object".to_string())?;
        let get = |k: &str| obj.iter().find(|(key, _)| key == k).map(|(_, val)| val);
        if let Some(p) = get("p") {
            let id = p
                .as_scalar_string()
                .and_then(|s| s.parse::<u32>().ok())
                .ok_or_else(|| "invalid pane id".to_string())?;
            return Ok(Self::Leaf(id));
        }
        let o = get("o")
            .and_then(|val| val.as_scalar_string())
            .and_then(|s| s.parse::<u8>().ok())
            .ok_or_else(|| "missing orientation".to_string())?;
        let orientation = match o {
            0 => SplitOrientation::Horizontal,
            1 => SplitOrientation::Vertical,
            _ => return Err(format!("bad orientation: {o}")),
        };
        let ratio = get("r")
            .and_then(|val| val.as_scalar_string())
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(0.5)
            .clamp(MIN_RATIO, MAX_RATIO);
        let a = Self::from_json_value(get("a").ok_or_else(|| "missing a".to_string())?)?;
        let b = Self::from_json_value(get("b").ok_or_else(|| "missing b".to_string())?)?;
        Ok(Self::Branch {
            orientation,
            ratio,
            a: Box::new(a),
            b: Box::new(b),
        })
    }

    #[allow(dead_code)]
    pub fn from_json_str(raw: &str) -> Result<Self, String> {
        let v = parse_relaxed_json(raw)?;
        Self::from_json_value(&v)
    }
}

/// Запись панели внутри `PaneManager`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneEntry {
    pub pane_id: u32,
    pub session_id: u64,
}

/// Менеджер сплит-панелей: дерево, привязка `pane_id -> session_id` и фокус.
#[derive(Clone, Debug)]
pub struct PaneManager {
    pub tree: SplitNode,
    panes: Vec<PaneEntry>,
    focused_id: u32,
    next_id: u32,
}

impl PaneManager {
    pub fn new(initial_session_id: u64) -> Self {
        Self {
            tree: SplitNode::leaf(0),
            panes: vec![PaneEntry {
                pane_id: 0,
                session_id: initial_session_id,
            }],
            focused_id: 0,
            next_id: 1,
        }
    }

    /// Собирает сохранённую раскладку: `sessions` задаёт сеанс каждого листа `tree`.
    pub fn restore(tree: SplitNode, sessions: Vec<(u32, u64)>, focused: u32) -> Self {
        let panes: Vec<_> =
            sessions.into_iter().map(|(pane_id, session_id)| PaneEntry { pane_id, session_id }).collect();
        let focused_id = panes.iter().find(|p| p.pane_id == focused).or(panes.first()).map_or(0, |p| p.pane_id);
        let next_id = panes.iter().map(|p| p.pane_id + 1).max().unwrap_or(1);
        Self { tree, panes, focused_id, next_id }
    }

    pub fn count(&self) -> usize {
        self.panes.len()
    }

    pub fn is_multi(&self) -> bool {
        self.panes.len() > 1
    }

    pub fn focused_id(&self) -> u32 {
        self.focused_id
    }

    pub fn focused_session_id(&self) -> Option<u64> {
        self.session_of(self.focused_id)
            .or_else(|| self.panes.first().map(|p| p.session_id))
    }

    pub fn session_of(&self, pane_id: u32) -> Option<u64> {
        self.panes
            .iter()
            .find(|p| p.pane_id == pane_id)
            .map(|p| p.session_id)
    }

    pub fn pane_for_session(&self, session_id: u64) -> Option<u32> {
        self.panes
            .iter()
            .find(|p| p.session_id == session_id)
            .map(|p| p.pane_id)
    }

    /// Порядковый индекс панели в раскладке (`0..count`), используется для цветов и маркеров `·P1`.
    pub fn display_index_of(&self, pane_id: u32) -> usize {
        self.tree
            .leaf_ids()
            .iter()
            .position(|&id| id == pane_id)
            .unwrap_or(0)
    }

    pub fn color_of(&self, pane_id: u32) -> u32 {
        PANE_COLORS[self.display_index_of(pane_id) % PANE_COLORS.len()]
    }

    /// Если сессия показана в панели при `count > 1`, возвращает `(display_index_0based, rgb_color)`.
    pub fn session_badge(&self, session_id: u64) -> Option<(usize, u32)> {
        if !self.is_multi() {
            return None;
        }
        let pane_id = self.pane_for_session(session_id)?;
        let idx = self.display_index_of(pane_id);
        Some((idx, PANE_COLORS[idx % PANE_COLORS.len()]))
    }

    pub fn focus(&mut self, pane_id: u32) -> Option<u64> {
        let sid = self.session_of(pane_id)?;
        self.focused_id = pane_id;
        Some(sid)
    }

    /// Разделяет панель `pane_id`, помещая `new_session_id` в новую панель. Фокус остаётся на месте.
    pub fn split(
        &mut self,
        pane_id: u32,
        orientation: SplitOrientation,
        new_session_id: u64,
    ) -> Option<u32> {
        if self.count() >= MAX_PANES || self.pane_for_session(new_session_id).is_some() {
            return None;
        }
        let new_id = self.next_id;
        if !self.tree.split(pane_id, orientation, new_id, MAX_PANES) {
            return None;
        }
        self.next_id += 1;
        self.panes.push(PaneEntry {
            pane_id: new_id,
            session_id: new_session_id,
        });
        Some(new_id)
    }

    /// Закрывает панель `pane_id`. Сеанс остаётся жить в `SessionManager`.
    /// Возвращает `Some(focused_session_id)` если панель была закрыта.
    pub fn close(&mut self, pane_id: u32) -> Option<u64> {
        if self.count() <= 1 {
            return None;
        }
        let was_focused = self.focused_id == pane_id;
        let replacement_first = self.tree.close(pane_id)?;
        self.panes.retain(|p| p.pane_id != pane_id);
        if was_focused {
            self.focused_id = replacement_first;
        }
        self.focused_session_id()
    }

    /// Keep this pane, including its render identity. Other sessions stay alive.
    pub fn keep_only(&mut self, session_id: u64) -> Option<u32> {
        let id = self.pane_for_session(session_id)?;
        self.tree = SplitNode::leaf(id);
        self.panes.retain(|p| p.pane_id == id);
        self.focused_id = id;
        Some(id)
    }

    /// Selecting a visible session focuses its pane without rearranging the workspace.
    pub fn select_session(&mut self, session_id: u64) {
        if let Some(pane_id) = self.pane_for_session(session_id) {
            self.focus(pane_id);
        } else {
            self.assign(self.focused_id, session_id);
        }
    }

    /// Назначает сеанс `session_id` в панель `pane_id`.
    /// Если сеанс уже открыт в другой панели, панели обмениваются сеансами.
    pub fn assign(&mut self, pane_id: u32, session_id: u64) -> bool {
        let Some(target_idx) = self.panes.iter().position(|p| p.pane_id == pane_id) else {
            return false;
        };
        if self.panes[target_idx].session_id == session_id {
            return false;
        }
        if let Some(other_idx) = self.panes.iter().position(|p| p.session_id == session_id) {
            let mine = self.panes[target_idx].session_id;
            self.panes[other_idx].session_id = mine;
            self.panes[target_idx].session_id = session_id;
        } else {
            self.panes[target_idx].session_id = session_id;
        }
        true
    }

    /// Перестыковывает `src_id` к `dst_id` и переводит фокус на `src_id`.
    pub fn dock(&mut self, src_id: u32, dst_id: u32, zone: DropZone) -> Option<u64> {
        if !self.tree.dock(src_id, dst_id, zone) {
            return None;
        }
        self.focus(src_id)
    }

    /// Обрабатывает закрытие сеанса: подставляет свободный сеанс или закрывает панель.
    /// Возвращает актуальный `focused_session_id`.
    pub fn on_session_closed(
        &mut self,
        closed_session_id: u64,
        remaining_session_ids: &[u64],
    ) -> Option<u64> {
        if remaining_session_ids.is_empty() {
            return None;
        }
        if let Some(pane_id) = self.pane_for_session(closed_session_id) {
            let free = remaining_session_ids
                .iter()
                .copied()
                .find(|&sid| self.pane_for_session(sid).is_none());
            if let Some(free_sid) = free {
                self.assign(pane_id, free_sid);
            } else if self.count() > 1 {
                self.close(pane_id);
            } else {
                // Единственная панель — привязываем к первому оставшемуся сеансу.
                if let Some(p) = self.panes.first_mut() {
                    p.session_id = remaining_session_ids[0];
                }
            }
        }
        self.focused_session_id()
    }

    /// Пространственный поиск соседа по вычисленным прямоугольникам (как `PaneManager.neighbor`).
    pub fn neighbor(rects: &[PaneLayoutRect], pane_id: u32, dir: PaneDir) -> Option<u32> {
        if rects.len() <= 1 {
            return None;
        }
        let me = rects.iter().find(|r| r.pane_id == pane_id)?;
        let (cx, cy) = (me.rect.center_x(), me.rect.center_y());
        let mut best: Option<(u32, f32)> = None;
        for other in rects {
            if other.pane_id == pane_id {
                continue;
            }
            let dx = other.rect.center_x() - cx;
            let dy = other.rect.center_y() - cy;
            let ok = match dir {
                PaneDir::Right => dx > 0.0 && dx >= dy.abs(),
                PaneDir::Left => dx < 0.0 && -dx >= dy.abs(),
                PaneDir::Down => dy > 0.0 && dy >= dx.abs(),
                PaneDir::Up => dy < 0.0 && -dy >= dx.abs(),
                PaneDir::Any => true,
            };
            if !ok {
                continue;
            }
            let dist = dx * dx + dy * dy;
            if best.is_none_or(|(_, d)| dist < d) {
                best = Some((other.pane_id, dist));
            }
        }
        best.map(|(id, _)| id)
    }

    pub fn focus_neighbor(&mut self, rects: &[PaneLayoutRect], dir: PaneDir) -> Option<u64> {
        let next = Self::neighbor(rects, self.focused_id, dir)?;
        self.focus(next)
    }

    pub fn swap_with_neighbor(&mut self, pane_id: u32, rects: &[PaneLayoutRect]) -> bool {
        let Some(other_id) = Self::neighbor(rects, pane_id, PaneDir::Any) else {
            return false;
        };
        let Some(other_sid) = self.session_of(other_id) else {
            return false;
        };
        self.assign(pane_id, other_sid)
    }

    pub fn layout(&self, bounds: SplitRect) -> (Vec<PaneLayoutRect>, Vec<DividerLayout>) {
        self.tree.layout(bounds)
    }

    pub fn set_divider_ratio(&mut self, path: &[bool], ratio: f32) -> bool {
        self.tree.set_ratio_at_path(path, ratio)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_close_and_max_panes() {
        let mut mgr = PaneManager::new(10);
        assert_eq!(mgr.count(), 1);
        assert!(!mgr.is_multi());
        assert_eq!(mgr.focused_session_id(), Some(10));

        let p1 = mgr.split(0, SplitOrientation::Horizontal, 20).expect("split 1");
        assert_eq!(mgr.count(), 2);
        assert_eq!(mgr.focused_id(), 0); // focus stays put

        let p2 = mgr.split(p1, SplitOrientation::Vertical, 30).expect("split 2");
        let p3 = mgr.split(0, SplitOrientation::Vertical, 40).expect("split 3");
        assert_eq!(mgr.count(), 4);
        assert!(mgr.split(p3, SplitOrientation::Horizontal, 50).is_none()); // max 4

        mgr.focus(p2);
        assert_eq!(mgr.focused_session_id(), Some(30));
        let next_focus = mgr.close(p2).expect("close p2");
        assert_eq!(mgr.count(), 3);
        assert_eq!(next_focus, 20); // sibling p1 takes focus
        assert_eq!(mgr.focused_id(), p1);
    }

    #[test]
    fn dock_all_zones_and_swap() {
        let mut tree = SplitNode::leaf(0);
        assert!(tree.split(0, SplitOrientation::Horizontal, 1, MAX_PANES));
        assert!(tree.split(1, SplitOrientation::Vertical, 2, MAX_PANES));
        assert_eq!(tree.leaf_ids(), vec![0, 1, 2]);

        // Center = swap
        assert!(tree.dock(0, 2, DropZone::Center));
        assert_eq!(tree.leaf_ids(), vec![2, 1, 0]);

        // Top of pane 1 -> 0 placed above 1
        assert!(tree.dock(0, 1, DropZone::Top));
        assert_eq!(tree.leaf_ids(), vec![2, 0, 1]);

        // Left of pane 2 -> 1 placed left of 2
        assert!(tree.dock(1, 2, DropZone::Left));
        assert_eq!(tree.leaf_ids(), vec![1, 2, 0]);
    }

    #[test]
    fn zone_for_edges_and_center() {
        assert_eq!(SplitNode::zone_for(0.5, 0.5), DropZone::Center);
        assert_eq!(SplitNode::zone_for(0.1, 0.5), DropZone::Left);
        assert_eq!(SplitNode::zone_for(0.9, 0.5), DropZone::Right);
        assert_eq!(SplitNode::zone_for(0.5, 0.1), DropZone::Top);
        assert_eq!(SplitNode::zone_for(0.5, 0.9), DropZone::Bottom);
    }

    #[test]
    fn layout_and_divider_drag_clamping() {
        let mut mgr = PaneManager::new(1);
        let p1 = mgr.split(0, SplitOrientation::Horizontal, 2).unwrap();
        let bounds = SplitRect::new(0.0, 0.0, 408.0, 600.0);
        let (rects, divs) = mgr.layout(bounds);
        assert_eq!(rects.len(), 2);
        assert_eq!(divs.len(), 1);
        assert_eq!(rects[0].pane_id, 0);
        assert_eq!(rects[0].rect.w, 200.0);
        assert_eq!(divs[0].gap.x, 200.0);
        assert_eq!(divs[0].gap.w, DIVIDER_DP);
        assert_eq!(rects[1].pane_id, p1);
        assert_eq!(rects[1].rect.x, 208.0);
        assert_eq!(rects[1].rect.w, 200.0);

        assert!(divs[0].hit_test(204.0, 300.0));
        assert!(divs[0].hit_test(193.0, 300.0)); // inside 24dp touch zone
        assert!(!divs[0].hit_test(180.0, 300.0));

        // Drag to far left -> clamped to MIN_RATIO (0.15)
        let r = divs[0].ratio_for_point(0.0, 300.0).unwrap();
        assert!((r - MIN_RATIO).abs() < 1e-4);
        assert!(mgr.set_divider_ratio(&divs[0].path, r));

        // Neighbor lookup
        assert_eq!(PaneManager::neighbor(&rects, 0, PaneDir::Right), Some(p1));
        assert_eq!(PaneManager::neighbor(&rects, p1, PaneDir::Left), Some(0));
        assert_eq!(PaneManager::neighbor(&rects, 0, PaneDir::Left), None);
    }

    #[test]
    fn assign_swaps_and_session_close_fallback() {
        let mut mgr = PaneManager::new(1);
        let p1 = mgr.split(0, SplitOrientation::Horizontal, 2).unwrap();

        // Assign session 2 to pane 0 -> swaps with pane 1
        assert!(mgr.assign(0, 2));
        assert_eq!(mgr.session_of(0), Some(2));
        assert_eq!(mgr.session_of(p1), Some(1));

        // Close session 2 while session 3 is free -> pane 0 gets session 3
        mgr.on_session_closed(2, &[1, 3]);
        assert_eq!(mgr.count(), 2);
        assert_eq!(mgr.session_of(0), Some(3));

        // Close session 3 with no free session -> pane 0 closes, p1 remains
        let foc = mgr.on_session_closed(3, &[1]);
        assert_eq!(mgr.count(), 1);
        assert_eq!(foc, Some(1));
    }

    #[test]
    fn json_round_trip() {
        let mut tree = SplitNode::leaf(0);
        tree.split(0, SplitOrientation::Horizontal, 1, MAX_PANES);
        tree.split(1, SplitOrientation::Vertical, 2, MAX_PANES);
        tree.set_ratio_at_path(&[], 0.35);
        let s = tree.to_json_string();
        let parsed = SplitNode::from_json_str(&s).expect("parse split json");
        assert_eq!(parsed.leaf_ids(), vec![0, 1, 2]);
        match parsed {
            SplitNode::Branch {
                orientation, ratio, ..
            } => {
                assert_eq!(orientation, SplitOrientation::Horizontal);
                assert!((ratio - 0.35).abs() < 0.001);
            }
            _ => panic!("expected branch"),
        }
    }

    #[test]
    fn nested_resize_preserves_both_sides_after_ime_shrink() {
        use SplitOrientation::Vertical;
        let mut mgr = PaneManager::new(10);
        let bottom = mgr.split(0, Vertical, 20).unwrap();
        mgr.split(0, Vertical, 30).unwrap();
        mgr.split(bottom, Vertical, 40).unwrap();
        let (_, dividers) = mgr.layout(SplitRect::new(0., 0., 360., 400.));
        let limit = dividers[0].ratio_for_point(1., 0.).unwrap();
        assert!((limit - (2. * MIN_PANE_HEIGHT_DP + DIVIDER_DP) / 392.).abs() < 1e-5);
        mgr.set_divider_ratio(&[], limit);
        for height in [800., 300., 216., 120., 17., 4., 0.] {
            let (panes, dividers) = mgr.layout(SplitRect::new(0., 0., 360., height));
            assert_eq!((panes.len(), dividers.len()), (4, 3));
            let total = panes.iter().map(|p| p.rect.h).sum::<f32>()
                + dividers.iter().map(|d| d.gap.h).sum::<f32>();
            assert!((total - height).abs() < 0.001);
            for p in panes {
                assert!(p.rect.h >= 0. && p.rect.bottom() <= height + 0.001);
                if height >= 216. {
                    assert!(p.rect.h >= MIN_PANE_DP);
                }
            }
        }
    }

    #[test]
    fn selecting_visible_session_only_changes_focus() {
        let mut mgr = PaneManager::new(10);
        let right = mgr.split(0, SplitOrientation::Horizontal, 20).unwrap();
        assert!(mgr.split(0, SplitOrientation::Vertical, 20).is_none());
        mgr.select_session(20);
        assert_eq!(mgr.focused_id(), right);
        assert_eq!(mgr.session_of(0), Some(10));
        mgr.select_session(30);
        assert_eq!(mgr.session_of(right), Some(30));
        assert_eq!(mgr.session_of(0), Some(10));
    }
}

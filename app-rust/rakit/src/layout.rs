//! Раскладка: блоки, flex, grid и позиционирование считает taffy,
//! строки текста этот крейт (`inline.rs`).
use crate::cascade::blockify;
use crate::dom::{Dom, Id, Kind, NONE};
use crate::form::Control;
use crate::inline::{Flow, FlowBuilder};
use crate::style::*;
use crate::text::{line_height, Shaper};
use crate::value::{Len, Math, Units};
use std::collections::HashMap;
use std::sync::Arc;
use taffy::prelude::{AvailableSpace, NodeId, Rect, Size};
use taffy::{
    BlockContext, Cache, CacheTree, LayoutBlockContainer, LayoutContainingBlock, LayoutFlexboxContainer,
    LayoutGridContainer, LayoutInput, LayoutOutput, LayoutPartialTree, Point, RunMode, TraversePartialTree,
};

pub type TStyle = taffy::Style<Arc<str>>;

pub enum BoxKind {
    Block,
    Flex,
    Grid,
    /// Строки текста.
    Lines(Box<Flow>),
    /// Картинка с естественным размером.
    Image(f32, f32),
    /// Элемент формы: ширина, высота, базовая линия.
    Control(f32, f32, f32),
}

pub struct LBox {
    /// Узел документа или `NONE` у безымянной обёртки.
    pub node: Id,
    pub kind: BoxKind,
    pub children: Vec<usize>,
    /// Абсолютные элементы, для которых это содержащий блок.
    pub hoisted: Vec<usize>,
    pub css: Arc<Style>,
    pub ts: Arc<TStyle>,
    pub layout: taffy::Layout,
    /// Левый верхний угол рамки в координатах документа, с прокруткой.
    pub x: f32,
    pub y: f32,
    /// То же место для строк внутри: со своей прокруткой.
    pub inner: (f32, f32),
    /// Коробка, относительно которой стоит эта.
    pub anchor: usize,
    /// Первая базовая линия от верха рамки.
    first: Option<f32>,
    /// Размер содержимого области прокрутки.
    scroll: (f32, f32),
    grid: taffy::DetailedLayoutInfo<Arc<str>>,
}

pub const NO_BOX: usize = usize::MAX;

pub struct Tree<'a> {
    pub boxes: Vec<LBox>,
    #[allow(clippy::vec_box)] // taffy хранит указатели на эти значения
    calcs: Vec<Box<Kept>>,
    /// Кэш taffy для каждой коробки: нужен только на время раскладки.
    caches: Vec<Cache>,
    pub shaper: &'a mut Shaper,
}

struct Step {
    b: usize,
    anchor: usize,
    /// Место относительно родителя.
    at: (f32, f32),
    sticky: bool,
    scrolls: bool,
}

/// Готовая раскладка одного документа.
#[derive(Default)]
pub struct Layout {
    pub boxes: Vec<LBox>,
    /// Коробка каждого узла документа.
    pub of: Vec<usize>,
    /// Строчные элементы: коробка со строками и номер в `Flow::spans`.
    pub spans: HashMap<Id, (usize, u32)>,
    /// Тексты: коробка со строками и номера в `Flow::texts`.
    pub texts: HashMap<Id, (usize, Vec<u32>)>,
    pub root: usize,
    /// Докуда рисует коробка со всем содержимым, от её угла. `None`: где угодно.
    ink: Vec<Option<R>>,
    /// Порядок расстановки коробок, один на раскладку.
    steps: Vec<Step>,
    /// Дети коробки идут сверху вниз: видимых можно искать делением пополам.
    ordered: Vec<bool>,
}

pub struct Input<'a> {
    pub dom: &'a Dom,
    pub root: Id,
    pub width: f32,
    pub height: f32,
    pub image_size: &'a dyn Fn(&str) -> Option<(f32, f32)>,
}

impl Layout {
    /// Меняет стили, от которых раскладка не зависит.
    pub(crate) fn restyle(&mut self, swaps: &[(Arc<Style>, Arc<Style>)]) {
        // Старые стили живы в `swaps`, поэтому адреса не повторяются.
        let map: HashMap<*const Style, &Arc<Style>> = swaps.iter().map(|(a, b)| (Arc::as_ptr(a), b)).collect();
        let fix = |css: &mut Arc<Style>| {
            if let Some(new) = map.get(&Arc::as_ptr(css)) {
                *css = (*new).clone();
            }
        };
        for b in &mut self.boxes {
            fix(&mut b.css);
            if let BoxKind::Lines(f) = &mut b.kind {
                f.restyle(&fix);
            }
        }
        self.measure_ink();
    }
}

pub fn run(input: &Input, shaper: &mut Shaper) -> Layout {
    shaper.tick();
    let mut tree = Tree { boxes: Vec::new(), calcs: Vec::new(), caches: Vec::new(), shaper };
    let Some(root) = build_element(&mut tree, input, input.root, true) else { return Layout::default() };
    // Корень держит абсолютные элементы без своего содержащего блока.
    let space = Size { width: AvailableSpace::Definite(input.width), height: AvailableSpace::Definite(input.height) };
    taffy::compute_root_layout(&mut tree, NodeId::from(root), space);
    let boxes = std::mem::take(&mut tree.boxes);
    let mut of = vec![NO_BOX; input.dom.nodes.len()];
    for (i, b) in boxes.iter().enumerate() {
        if b.node != NONE {
            // У кнопки обёртка внутри идёт позже самой кнопки.
            if of[b.node as usize] == NO_BOX {
                of[b.node as usize] = i;
            }
        }
    }
    let mut out = Layout { boxes, of, spans: HashMap::new(), texts: HashMap::new(), root, ink: vec![], steps: vec![], ordered: vec![] };
    for (i, b) in out.boxes.iter().enumerate() {
        let BoxKind::Lines(f) = &b.kind else { continue };
        for (k, s) in f.spans.iter().enumerate().filter(|s| s.1.node != NONE) {
            out.spans.insert(s.node, (i, k as u32));
        }
        for (k, t) in f.texts.iter().enumerate().filter(|t| t.1.node != NONE) {
            out.texts.entry(t.node).or_insert((i, vec![])).1.push(k as u32);
        }
    }
    for b in 0..out.boxes.len() {
        if out.boxes[b].css.scrolls() {
            out.measure_scroll(b);
        }
    }
    out
}

impl Tree<'_> {
    pub fn push(&mut self, node: Id, kind: BoxKind, children: Vec<usize>, css: Arc<Style>, ts: TStyle) -> usize {
        self.caches.push(Cache::new());
        self.boxes.push(LBox {
            node,
            kind,
            children,
            hoisted: vec![],
            css,
            ts: Arc::new(ts),
            layout: taffy::Layout::with_order(0),
            x: 0.0,
            y: 0.0,
            inner: (0.0, 0.0),
            anchor: NO_BOX,
            first: None,
            scroll: (0.0, 0.0),
            grid: taffy::DetailedLayoutInfo::None,
        });
        self.boxes.len() - 1
    }

    fn calc(&mut self, px: f32, pct: f32) -> *const () {
        self.keep(Math::Units(Units { px, pct, ..Units::default() }))
    }
    fn keep(&mut self, m: Math) -> *const () {
        self.calcs.push(Box::new(Kept(m)));
        let last: *const Kept = &**self.calcs.last().expect("just pushed");
        last.cast()
    }
    fn lp(&mut self, l: &Len) -> taffy::LengthPercentage {
        match l {
            Len::Lin { px, pct } if *pct == 0.0 => taffy::LengthPercentage::length(*px),
            Len::Lin { px, pct } if *px == 0.0 => taffy::LengthPercentage::percent(pct / 100.0),
            Len::Lin { px, pct } => taffy::LengthPercentage::calc(self.calc(*px, *pct)),
            Len::Calc(m) => taffy::LengthPercentage::calc(self.keep((**m).clone())),
            _ => taffy::LengthPercentage::length(0.0),
        }
    }
    fn lpa(&mut self, l: &Len) -> taffy::LengthPercentageAuto {
        match l {
            Len::Lin { px, pct } if *pct == 0.0 => taffy::LengthPercentageAuto::length(*px),
            Len::Lin { px, pct } if *px == 0.0 => taffy::LengthPercentageAuto::percent(pct / 100.0),
            Len::Lin { px, pct } => taffy::LengthPercentageAuto::calc(self.calc(*px, *pct)),
            Len::Calc(m) => taffy::LengthPercentageAuto::calc(self.keep((**m).clone())),
            _ => taffy::LengthPercentageAuto::auto(),
        }
    }
    fn dim(&mut self, l: &Len) -> taffy::Dimension {
        match l {
            Len::Lin { px, pct } if *pct == 0.0 => taffy::Dimension::length(*px),
            Len::Lin { px, pct } if *px == 0.0 => taffy::Dimension::percent(pct / 100.0),
            Len::Lin { px, pct } => taffy::Dimension::calc(self.calc(*px, *pct)),
            Len::Calc(m) => taffy::Dimension::calc(self.keep((**m).clone())),
            Len::MinContent => taffy::Dimension::min_content(),
            Len::MaxContent => taffy::Dimension::max_content(),
            Len::FitContent => taffy::Dimension::fit_content(),
            Len::Content => taffy::Dimension::content(),
            _ => taffy::Dimension::auto(),
        }
    }

    /// Стиль CSS в виде, который понимает taffy.
    pub fn convert(&mut self, s: &Style) -> TStyle {
        let b = s.borders();
        let px = taffy::LengthPercentage::length;
        let ovf = |o: Overflow| match o {
            Overflow::Visible => taffy::Overflow::Visible,
            Overflow::Clip => taffy::Overflow::Clip,
            _ => taffy::Overflow::Hidden,
        };
        let inline_level = matches!(s.display, Display::Inline | Display::InlineBlock | Display::FlowRoot);
        let mut t = TStyle {
            display: match blockify(s.display) {
                Display::Flex => taffy::Display::Flex,
                Display::Grid => taffy::Display::Grid,
                Display::None => taffy::Display::None,
                _ if inline_level => taffy::Display::FlowRoot,
                _ => taffy::Display::Block,
            },
            box_sizing: match s.box_sizing {
                BoxSizing::ContentBox => taffy::BoxSizing::ContentBox,
                BoxSizing::BorderBox => taffy::BoxSizing::BorderBox,
            },
            overflow: Point { x: ovf(s.overflow_x), y: ovf(s.overflow_y) },
            float: match s.float {
                FloatSide::None => taffy::Float::None,
                FloatSide::Left => taffy::Float::Left,
                FloatSide::Right => taffy::Float::Right,
            },
            clear: match s.clear {
                Clear::None => taffy::Clear::None,
                Clear::Left => taffy::Clear::Left,
                Clear::Right => taffy::Clear::Right,
                Clear::Both => taffy::Clear::Both,
            },
            position: match s.position {
                Position::Static => taffy::Position::Static,
                Position::Relative => taffy::Position::Relative,
                Position::Absolute => taffy::Position::Absolute,
                Position::Fixed => taffy::Position::Fixed,
                // Сдвиг sticky считается после раскладки.
                Position::Sticky => taffy::Position::Sticky,
            },
            size: Size { width: self.dim(&s.width), height: self.dim(&s.height) },
            aspect_ratio: s.aspect_ratio,
            margin: Rect {
                left: self.lpa(&s.margin_left),
                right: self.lpa(&s.margin_right),
                top: self.lpa(&s.margin_top),
                bottom: self.lpa(&s.margin_bottom),
            },
            padding: Rect {
                left: self.lp(&s.padding_left),
                right: self.lp(&s.padding_right),
                top: self.lp(&s.padding_top),
                bottom: self.lp(&s.padding_bottom),
            },
            border: Rect { left: px(b[3]), right: px(b[1]), top: px(b[0]), bottom: px(b[2]) },
            align_items: items(s.align_items),
            align_self: own(s.align_self),
            justify_items: items(s.justify_items),
            justify_self: own(s.justify_self),
            align_content: content(s.align_content),
            justify_content: content(s.justify_content),
            gap: Size { width: self.lp(&s.column_gap), height: self.lp(&s.row_gap) },
            flex_direction: match s.flex_direction {
                FlexDirection::Row => taffy::FlexDirection::Row,
                FlexDirection::RowReverse => taffy::FlexDirection::RowReverse,
                FlexDirection::Column => taffy::FlexDirection::Column,
                FlexDirection::ColumnReverse => taffy::FlexDirection::ColumnReverse,
            },
            flex_wrap: match s.flex_wrap {
                FlexWrap::NoWrap => taffy::FlexWrap::NoWrap,
                FlexWrap::Wrap => taffy::FlexWrap::Wrap,
                FlexWrap::WrapReverse => taffy::FlexWrap::WrapReverse,
            },
            flex_basis: self.dim(&s.flex_basis),
            flex_grow: s.flex_grow,
            flex_shrink: s.flex_shrink,
            ..TStyle::DEFAULT
        };
        // transform и filter держат абсолютные элементы, как и position.
        if s.position == Position::Static && (!s.transform.is_empty() || s.filter != crate::value::Filter::NONE) {
            t.position = taffy::Position::Relative;
        }
        if t.display == taffy::Display::Flex && is_column(s) {
            t.align_items = in_column(s.align_items).unwrap_or(t.align_items);
        }
        t.min_size = Size { width: self.lpa(&s.min_width), height: self.lpa(&s.min_height) };
        t.max_size = Size { width: self.lpa(&s.max_width), height: self.lpa(&s.max_height) };
        if s.position != Position::Static && s.position != Position::Sticky {
            t.inset =
                Rect { left: self.lpa(&s.left), right: self.lpa(&s.right), top: self.lpa(&s.top), bottom: self.lpa(&s.bottom) };
        }
        if t.display == taffy::Display::Grid {
            t.grid_template_columns = self.tracks(&s.grid_columns);
            t.grid_template_rows = self.tracks(&s.grid_rows);
            t.grid_auto_columns = self.auto_tracks(&s.grid_auto_columns);
            t.grid_auto_rows = self.auto_tracks(&s.grid_auto_rows);
            t.grid_auto_flow = match (s.grid_flow.column, s.grid_flow.dense) {
                (false, false) => taffy::GridAutoFlow::Row,
                (true, false) => taffy::GridAutoFlow::Column,
                (false, true) => taffy::GridAutoFlow::RowDense,
                (true, true) => taffy::GridAutoFlow::ColumnDense,
            };
            if !s.grid_areas.is_empty() {
                t.grid_template_areas = Some(taffy::GridTemplateAreas {
                    areas: area_rects(&s.grid_areas)
                        .into_iter()
                        .map(|(name, r0, r1, c0, c1)| taffy::GridTemplateArea {
                            name,
                            row_start: r0 as u16 + 1,
                            row_end: r1 as u16 + 2,
                            column_start: c0 as u16 + 1,
                            column_end: c1 as u16 + 2,
                        })
                        .collect(),
                    row_count: s.grid_areas.len() as u16,
                    column_count: s.grid_areas[0].len() as u16,
                });
            }
        }
        t.grid_column = taffy::Line { start: line(&s.grid_column_start), end: line(&s.grid_column_end) };
        t.grid_row = taffy::Line { start: line(&s.grid_row_start), end: line(&s.grid_row_end) };
        t
    }

    fn track(&mut self, t: &Track) -> taffy::TrackSizingFunction {
        use taffy::{MaxTrackSizingFunction as Max, MinTrackSizingFunction as Min};
        let min = match &t.0 {
            Breadth::MinContent => Min::min_content(),
            Breadth::MaxContent => Min::max_content(),
            Breadth::Len(Len::Lin { px, pct }) if *pct == 0.0 => Min::length(*px),
            Breadth::Len(Len::Lin { px, pct }) if *px == 0.0 => Min::percent(pct / 100.0),
            Breadth::Len(Len::Lin { px, pct }) => Min::calc(self.calc(*px, *pct)),
            Breadth::Len(Len::Calc(m)) => Min::calc(self.keep((**m).clone())),
            _ => Min::auto(),
        };
        let max = match &t.1 {
            Breadth::Fr(f) => Max::fr(*f),
            Breadth::MinContent => Max::min_content(),
            Breadth::MaxContent => Max::max_content(),
            Breadth::Len(Len::Lin { px, pct }) if *pct == 0.0 => Max::length(*px),
            Breadth::Len(Len::Lin { px, pct }) if *px == 0.0 => Max::percent(pct / 100.0),
            Breadth::Len(Len::Lin { px, pct }) => Max::calc(self.calc(*px, *pct)),
            Breadth::Len(Len::Calc(m)) => Max::calc(self.keep((**m).clone())),
            Breadth::FitContent(Len::Lin { px, pct }) if *pct == 0.0 => Max::fit_content_px(*px),
            Breadth::FitContent(Len::Lin { px, pct }) if *px == 0.0 => Max::fit_content_percent(pct / 100.0),
            Breadth::FitContent(Len::Lin { px, pct }) => Max::fit_content_calc(self.calc(*px, *pct)),
            Breadth::FitContent(Len::Calc(m)) => Max::fit_content_calc(self.keep((**m).clone())),
            _ => Max::auto(),
        };
        taffy::MinMax { min, max }
    }
    fn auto_tracks(&mut self, t: &Tracks) -> Vec<taffy::TrackSizingFunction> {
        t.iter()
            .filter_map(|i| match i {
                TrackItem::One(t) => Some(self.track(t)),
                _ => None,
            })
            .collect()
    }
    fn tracks(&mut self, t: &Tracks) -> Vec<taffy::GridTemplateComponent<Arc<str>>> {
        t.iter()
            .map(|i| match i {
                TrackItem::One(t) => taffy::GridTemplateComponent::Single(self.track(t)),
                TrackItem::Repeat(n, list) => taffy::GridTemplateComponent::Repeat(taffy::GridTemplateRepetition {
                    count: match n {
                        RepeatCount::Count(n) => taffy::RepetitionCount::Count(*n),
                        RepeatCount::Fill => taffy::RepetitionCount::AutoFill,
                        RepeatCount::Fit => taffy::RepetitionCount::AutoFit,
                    },
                    tracks: list.iter().map(|t| self.track(t)).collect(),
                    line_names: vec![],
                }),
            })
            .collect()
    }
}

fn line(l: &GridLine) -> taffy::GridPlacement<Arc<str>> {
    match l {
        GridLine::Auto => taffy::GridPlacement::Auto,
        GridLine::Line(n) => taffy::GridPlacement::Line((*n).into()),
        GridLine::Span(n) => taffy::GridPlacement::Span(*n),
        GridLine::Name(n) => taffy::GridPlacement::NamedLine(n.clone(), 0),
    }
}
fn safety(a: Align) -> taffy::AlignmentSafety {
    if a.safe { taffy::AlignmentSafety::Safe } else { taffy::AlignmentSafety::Default }
}
fn items(a: Align) -> taffy::AlignItems {
    use AlignWord::*;
    use taffy::AlignItems as A;
    let r = match a.word {
        Stretch => A::STRETCH,
        Start | Left => A::START,
        End | Right => A::END,
        SelfStart => A::SELF_START,
        SelfEnd => A::SELF_END,
        FlexStart => A::FLEX_START,
        FlexEnd => A::FLEX_END,
        Center => A::CENTER,
        // У последней базовой линии запасное выравнивание это конец.
        Baseline if a.last => A::END,
        Baseline => A::BASELINE,
        _ => A::NORMAL,
    };
    r.with_safety(safety(a))
}
fn is_column(s: &Style) -> bool {
    matches!(s.flex_direction, FlexDirection::Column | FlexDirection::ColumnReverse)
}
/// В колонке базовой линии нет: остаётся запасное выравнивание.
fn in_column(a: Align) -> Option<taffy::AlignItems> {
    let to = if a.last { taffy::AlignItems::FLEX_END } else { taffy::AlignItems::FLEX_START };
    (a.word == AlignWord::Baseline).then_some(to)
}
fn own(a: Align) -> Option<taffy::AlignItems> {
    (a.word != AlignWord::Auto).then(|| items(a))
}
fn content(a: Align) -> taffy::AlignContent {
    use AlignWord::*;
    use taffy::AlignContent as A;
    let r = match a.word {
        Stretch => A::STRETCH,
        Start | Left => A::START,
        End | Right => A::END,
        FlexStart => A::FLEX_START,
        FlexEnd => A::FLEX_END,
        Center => A::CENTER,
        Baseline if a.last => A::END,
        Baseline => A::START,
        SpaceBetween => A::SPACE_BETWEEN,
        SpaceAround => A::SPACE_AROUND,
        SpaceEvenly => A::SPACE_EVENLY,
        _ => A::NORMAL,
    };
    r.with_safety(safety(a))
}

// ---------------------------------------------------------------- дерево коробок

/// Содержимое элемента по порядку: текст, псевдоэлементы и дети.
pub enum Part<'a> {
    Child(Id),
    Generated(&'a Arc<Style>, bool),
}

pub fn parts<'a>(dom: &'a Dom, id: Id, out: &mut Vec<Part<'a>>) {
    let Some(e) = dom.elem(id) else { return };
    out.extend(e.before.as_ref().map(|s| Part::Generated(s, true)));
    for c in &dom.node(id).children {
        match &dom.node(*c).kind {
            Kind::Element(k) if k.style.display == Display::Contents => parts(dom, *c, out),
            Kind::Element(k) if k.style.display == Display::None => {}
            Kind::Element(_) | Kind::Text(_) => out.push(Part::Child(*c)),
            _ => {}
        }
    }
    out.extend(e.after.as_ref().map(|s| Part::Generated(s, false)));
}

pub fn inline_level(s: &Style) -> bool {
    matches!(s.display, Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid)
}

/// Коробка элемента вместе с содержимым. `block` убирает строчность.
pub fn build_element(t: &mut Tree, input: &Input, id: Id, block: bool) -> Option<usize> {
    let e = input.dom.elem(id)?;
    if e.style.display == Display::None {
        return None;
    }
    let css = e.style.clone();
    let mut ts = t.convert(&css);
    if block && ts.display == taffy::Display::FlowRoot && css.display != Display::FlowRoot {
        ts.display = taffy::Display::Block;
    }
    if &*e.tag == "img" {
        let size = e.attr("src").and_then(|s| (input.image_size)(s)).unwrap_or((0.0, 0.0));
        ts.item_is_replaced = true;
        if ts.aspect_ratio.is_none() && size.0 > 0.0 && size.1 > 0.0 {
            ts.aspect_ratio = Some(size.0 / size.1);
        }
        return Some(t.push(id, BoxKind::Image(size.0, size.1), vec![], css, ts));
    }
    if let Some(c) = &e.control {
        let m = t.shaper.metrics(&css);
        let (w, h, base) = match c {
            Control::Hidden => return None,
            Control::Check { .. } => (13.0, 13.0, 13.0),
            Control::Range { .. } => (129.0, 16.0, 16.0),
            Control::Text(_) => {
                let size = e.attr("size").and_then(|s| s.trim().parse::<f32>().ok()).filter(|s| *s >= 1.0).unwrap_or(20.0);
                let extra = if m.max_width > 0.0 { m.max_width.round() - m.avg_width.round() } else { 0.0 };
                let h = line_height(&css, &m);
                let half = ((h - m.ascent - m.descent) * 0.5 + 0.5).floor();
                (m.avg_width.round() * size.trunc() + extra, h, half + m.ascent)
            }
        };
        ts.item_is_replaced = !matches!(c, Control::Text(_));
        ts.item_is_compressible_replaced = true;
        return Some(t.push(id, BoxKind::Control(w, h, base), vec![], css, ts));
    }
    let mut list = Vec::new();
    parts(input.dom, id, &mut list);
    let display = ts.display;
    let index = t.push(id, BoxKind::Block, vec![], css.clone(), ts);
    match display {
        taffy::Display::Flex | taffy::Display::Grid => {
            t.boxes[index].kind = if display == taffy::Display::Flex { BoxKind::Flex } else { BoxKind::Grid };
            t.boxes[index].children = flex_items(t, input, &css, list);
        }
        _ if &*e.tag == "button" => {
            // Содержимое кнопки стоит по центру высоты, как в браузере.
            let inner = t.push(NONE, BoxKind::Block, vec![], anonymous(&css), TStyle { display: taffy::Display::FlowRoot, ..TStyle::DEFAULT });
            block_content(t, input, inner, &css, list);
            let b = &mut t.boxes[index];
            b.kind = BoxKind::Flex;
            b.children = vec![inner];
            let ts = Arc::make_mut(&mut b.ts);
            ts.display = taffy::Display::Flex;
            ts.flex_direction = taffy::FlexDirection::Column;
            ts.justify_content = taffy::AlignContent::SAFE_CENTER;
            ts.align_items = taffy::AlignItems::STRETCH;
            Arc::make_mut(&mut t.boxes[inner].ts).flex_shrink = 0.0;
        }
        _ => block_content(t, input, index, &css, list),
    }
    Some(index)
}

/// Стиль безымянной обёртки: только наследуемое.
fn anonymous(css: &Arc<Style>) -> Arc<Style> {
    let mut s = Style::inherit(css);
    s.display = Display::Block;
    Arc::new(s)
}

fn flex_items(t: &mut Tree, input: &Input, css: &Arc<Style>, list: Vec<Part>) -> Vec<usize> {
    let mut out: Vec<(i32, usize)> = Vec::new();
    let mut run: Vec<Part> = Vec::new();
    fn flush(t: &mut Tree, input: &Input, css: &Arc<Style>, run: &mut Vec<Part>, out: &mut Vec<(i32, usize)>) {
        let parts = std::mem::take(run);
        let flow = FlowBuilder::run(t, input, css, parts);
        if !flow.is_blank() {
            let ts = TStyle { display: taffy::Display::Block, ..TStyle::DEFAULT };
            out.push((0, t.push(NONE, BoxKind::Lines(flow.into()), vec![], anonymous(css), ts)));
        }
    }
    for p in list {
        match p {
            Part::Child(c) if input.dom.elem(c).is_none() => run.push(p),
            Part::Child(c) => {
                flush(t, input, css, &mut run, &mut out);
                let order = input.dom.elem(c).map_or(0, |e| e.style.order);
                if let Some(b) = build_element(t, input, c, true) {
                    if let Some(a) = in_column(t.boxes[b].css.align_self).filter(|_| is_column(css) && blockify(css.display) == Display::Flex) {
                        Arc::make_mut(&mut t.boxes[b].ts).align_self = Some(a);
                    }
                    out.push((order, b));
                }
            }
            Part::Generated(s, before) => {
                flush(t, input, css, &mut run, &mut out);
                let order = s.order;
                let b = generated_box(t, input, s, before);
                Arc::make_mut(&mut t.boxes[b].ts).display = taffy::Display::Block;
                out.push((order, b));
            }
        }
    }
    flush(t, input, css, &mut run, &mut out);
    out.sort_by_key(|o| o.0);
    out.into_iter().map(|o| o.1).collect()
}

/// Коробка `::before` или `::after`, у которой есть размеры.
pub fn generated_box(t: &mut Tree, input: &Input, s: &Arc<Style>, _before: bool) -> usize {
    let ts = t.convert(s);
    let Content::Text(text) = &s.content else { return t.push(NONE, BoxKind::Block, vec![], s.clone(), ts) };
    let flow = FlowBuilder::text(t, input, s, text);
    t.push(NONE, BoxKind::Lines(flow.into()), vec![], s.clone(), ts)
}

fn block_content(t: &mut Tree, input: &Input, index: usize, css: &Arc<Style>, list: Vec<Part>) {
    let outside = |p: &Part| match p {
        Part::Child(c) => input.dom.elem(*c).is_some_and(|e| !inline_level(&e.style) && e.style.float == FloatSide::None && !is_absolute(&e.style)),
        Part::Generated(s, _) => !inline_level(s) && s.float == FloatSide::None && !is_absolute(s),
    };
    if !list.iter().any(outside) {
        let flow = FlowBuilder::run(t, input, css, list);
        // Одни float и абсолютные элементы без текста раскладывает taffy.
        if flow.is_blank() && flow.has_boxes() {
            t.boxes[index].children = flow.loose_boxes();
            return;
        }
        if !flow.is_blank() {
            t.boxes[index].children = flow.boxes();
            t.boxes[index].kind = BoxKind::Lines(flow.into());
        }
        return;
    }
    let mut children = Vec::new();
    let mut run = Vec::new();
    let flush = |t: &mut Tree, run: &mut Vec<Part>, children: &mut Vec<usize>| {
        if run.is_empty() {
            return;
        }
        let flow = FlowBuilder::run(t, input, css, std::mem::take(run));
        if flow.is_blank() {
            children.extend(flow.loose_boxes());
        } else {
            let kids = flow.boxes();
            let ts = TStyle { display: taffy::Display::Block, ..TStyle::DEFAULT };
            children.push(t.push(NONE, BoxKind::Lines(flow.into()), kids, anonymous(css), ts));
        }
    };
    for p in list {
        if !outside(&p) {
            run.push(p);
            continue;
        }
        flush(t, &mut run, &mut children);
        match p {
            Part::Child(c) => children.extend(build_element(t, input, c, true)),
            Part::Generated(s, b) => children.push(generated_box(t, input, s, b)),
        }
    }
    flush(t, &mut run, &mut children);
    t.boxes[index].children = children;
}

pub fn is_absolute(s: &Style) -> bool {
    matches!(s.position, Position::Absolute | Position::Fixed)
}

// ---------------------------------------------------------------- связь с taffy

pub fn ix(n: NodeId) -> usize {
    n.into()
}

impl TraversePartialTree for Tree<'_> {
    type ChildIter<'a>
        = std::iter::Map<std::iter::Copied<std::slice::Iter<'a, usize>>, fn(usize) -> NodeId>
    where
        Self: 'a;
    fn child_ids(&self, n: NodeId) -> Self::ChildIter<'_> {
        self.boxes[ix(n)].children.iter().copied().map(NodeId::from)
    }
    fn child_count(&self, n: NodeId) -> usize {
        self.boxes[ix(n)].children.len()
    }
    fn get_child_id(&self, n: NodeId, i: usize) -> NodeId {
        NodeId::from(self.boxes[ix(n)].children[i])
    }
}

impl CacheTree for Tree<'_> {
    fn cache_get(&mut self, n: NodeId, input: &LayoutInput) -> Option<LayoutOutput> {
        self.caches[ix(n)].get(input)
    }
    fn cache_store(&mut self, n: NodeId, input: &LayoutInput, output: LayoutOutput) {
        // Блоки с вертикальными полями taffy не запоминает, и во вложенных
        // flex-колонках замеры множатся. Замеру flex поля не нужны.
        let mut output = output;
        if input.run_mode == RunMode::ComputeSize && input.sizing_mode == taffy::SizingMode::ContentSize {
            output.top_margin = taffy::CollapsibleMarginSet::ZERO;
            output.bottom_margin = taffy::CollapsibleMarginSet::ZERO;
            output.margins_can_collapse_through = false;
        }
        self.caches[ix(n)].store(input, output);
    }
    fn cache_clear(&mut self, n: NodeId) {
        self.caches[ix(n)].clear();
    }
}

/// Taffy прячет в младших битах указателя свою метку, отсюда выравнивание.
#[repr(align(8))]
struct Kept(Math);

pub fn resolve_calc(p: *const (), basis: f32) -> f32 {
    // Указатель создал `Tree::calc`: значение живёт, пока жива раскладка.
    unsafe { &*p.cast::<Kept>() }.0.at(basis)
}

impl Tree<'_> {
    pub fn compute(&mut self, node: NodeId, inputs: LayoutInput, ctx: Option<&mut BlockContext<'_>>) -> LayoutOutput {
        if inputs.run_mode == RunMode::PerformHiddenLayout {
            return taffy::compute_hidden_layout(self, node);
        }
        taffy::compute_cached_layout(self, node, inputs, |t, node, inputs| {
            let b = &t.boxes[ix(node)];
            let root = b.ts.display == taffy::Display::FlowRoot;
            let mut out = match &b.kind {
                BoxKind::Flex => taffy::compute_flexbox_layout(t, node, inputs),
                BoxKind::Grid => taffy::compute_grid_layout(t, node, inputs),
                BoxKind::Block => taffy::compute_block_layout(t, node, inputs, if root { None } else { ctx }),
                BoxKind::Lines(_) => crate::inline::compute(t, node, inputs, if root { None } else { ctx }),
                BoxKind::Image(w, h) => {
                    let (w, h, style) = (*w, *h, b.ts.clone());
                    taffy::compute_leaf_layout(inputs, &&*style, resolve_calc, |known, _| {
                        let ratio = style.aspect_ratio.unwrap_or(1.0);
                        match (known.width, known.height) {
                            (Some(w), Some(h)) => Size { width: w, height: h },
                            (Some(w), None) => Size { width: w, height: w / ratio },
                            (None, Some(h)) => Size { width: h * ratio, height: h },
                            _ => Size { width: w, height: h },
                        }
                    })
                }
                BoxKind::Control(w, h, base) => {
                    let (w, h, base, style) = (*w, *h, *base, b.ts.clone());
                    let mut out = taffy::compute_leaf_layout(inputs, &&*style, resolve_calc, |_, _| Size { width: w, height: h });
                    let width = inputs.parent_size.width.unwrap_or(0.0);
                    let edge = |a: taffy::LengthPercentage| {
                        use taffy::ResolveOrZero;
                        a.resolve_or_zero(Some(width), resolve_calc)
                    };
                    let (top, bottom) = (edge(style.padding.top) + edge(style.border.top), edge(style.padding.bottom) + edge(style.border.bottom));
                    // Текст поля стоит по центру его высоты.
                    let room = out.size.height - top - bottom - h;
                    let first = if style.item_is_replaced { out.size.height } else { top + room / 2.0 + base };
                    out.baselines = taffy::Baselines { first: Some(first), last: Some(first) };
                    out
                }
            };
            if matches!(t.boxes[ix(node)].kind, BoxKind::Block) {
                t.limit_margin(node, &inputs, &mut out);
            }
            if inputs.run_mode == RunMode::PerformLayout {
                if matches!(t.boxes[ix(node)].kind, BoxKind::Flex) {
                    t.adjust_flex(node, &inputs, &mut out);
                }
                t.boxes[ix(node)].first = out.baselines.first;
                taffy::compute_oof_layout(t, node, &mut out);
            }
            out
        })
    }
}

impl Tree<'_> {
    /// Когда высоту обрезает `max-height`, отступ последнего ребёнка наружу не выходит.
    fn limit_margin(&self, node: NodeId, inputs: &LayoutInput, out: &mut LayoutOutput) {
        use taffy::{MaybeResolve, ResolveOrZero};
        let ts = &self.boxes[ix(node)].ts;
        let max: Option<f32> = ts.max_size.height.maybe_resolve(inputs.parent_size.height, resolve_calc);
        let Some(mut max) = max else { return };
        if ts.box_sizing == taffy::BoxSizing::ContentBox {
            let base = inputs.parent_size.width;
            max += (ts.padding.resolve_or_zero(base, resolve_calc) + ts.border.resolve_or_zero(base, resolve_calc)).vertical_axis_sum();
        }
        if out.size.height >= max {
            let own = ts.margin.bottom.resolve_or_zero(inputs.parent_size.width, resolve_calc);
            out.bottom_margin = taffy::CollapsibleMarginSet::from_margin(own);
        }
    }

    /// То, чего нет в taffy: последняя базовая линия и начало перевёрнутых
    /// строк, которые не помещаются.
    fn adjust_flex(&mut self, node: NodeId, inputs: &LayoutInput, out: &mut LayoutOutput) {
        use taffy::ResolveOrZero;
        let me = ix(node);
        let css = self.boxes[me].css.clone();
        if blockify(css.display) != Display::Flex {
            return;
        }
        let kids: Vec<usize> = self.boxes[me].children.iter().copied().filter(|c| !is_absolute(&self.boxes[*c].css)).collect();
        let base = inputs.parent_size.width;
        let ts = self.boxes[me].ts.clone();
        let edge = ts.padding.resolve_or_zero(base, resolve_calc) + ts.border.resolve_or_zero(base, resolve_calc);
        let column = is_column(&css);
        let reverse = matches!(css.flex_direction, FlexDirection::RowReverse | FlexDirection::ColumnReverse);
        let pull = |t: &mut Self, vertical: bool| {
            let end = if vertical { out.size.height - edge.bottom } else { out.size.width - edge.right };
            let far = |b: &usize| {
                let l = &t.boxes[*b].layout;
                if vertical { l.location.y + l.size.height + l.margin.bottom } else { l.location.x + l.size.width + l.margin.right }
            };
            let over = kids.iter().map(far).fold(f32::MIN, f32::max) - end;
            if over > 0.01 {
                for k in &kids {
                    let at = &mut t.boxes[*k].layout.location;
                    *(if vertical { &mut at.y } else { &mut at.x }) -= over;
                }
            }
        };
        if reverse && css.flex_wrap == FlexWrap::NoWrap && css.justify_content.word == AlignWord::SpaceBetween {
            pull(self, column);
        }
        if css.flex_wrap == FlexWrap::WrapReverse && matches!(css.align_content.word, AlignWord::SpaceBetween | AlignWord::Stretch | AlignWord::Normal) {
            pull(self, !column);
        }
        if column {
            return;
        }
        // Нижние края таких элементов строки уже на одной линии.
        let mut lines: Vec<(f32, Vec<(usize, f32)>)> = Vec::new();
        for k in kids {
            let own = self.boxes[k].css.align_self;
            let a = if own.word == AlignWord::Auto { css.align_items } else { own };
            if a.word != AlignWord::Baseline || !a.last {
                continue;
            }
            let l = &self.boxes[k].layout;
            let bottom = l.location.y + l.size.height + l.margin.bottom;
            let below = l.size.height + l.margin.bottom - self.last_baseline(k).unwrap_or(l.size.height);
            match lines.iter_mut().find(|x| (x.0 - bottom).abs() < 0.01) {
                Some(x) => x.1.push((k, below)),
                None => lines.push((bottom, vec![(k, below)])),
            }
        }
        for (_, list) in lines {
            let most = list.iter().map(|x| x.1).fold(f32::MIN, f32::max);
            for (k, below) in list {
                self.boxes[k].layout.location.y -= most - below;
            }
        }
    }

    /// Последняя базовая линия готовой коробки от верха её рамки.
    pub fn last_baseline(&self, b: usize) -> Option<f32> {
        let x = &self.boxes[b];
        match &x.kind {
            BoxKind::Lines(f) => f.lines.iter().rev().find(|l| l.height > 0.0).map(|l| l.baseline),
            BoxKind::Block => {
                let flows = |c: &&usize| !is_absolute(&self.boxes[**c].css) && self.boxes[**c].css.float == FloatSide::None;
                x.children.iter().rev().filter(flows).find_map(|c| Some(self.boxes[*c].layout.location.y + self.last_baseline(*c)?))
            }
            _ if blockify(x.css.display) != Display::Flex && matches!(x.kind, BoxKind::Flex) => {
                let c = *x.children.first()?;
                Some(self.boxes[c].layout.location.y + self.last_baseline(c)?)
            }
            _ => x.first,
        }
    }
}

impl LayoutPartialTree for Tree<'_> {
    type CoreContainerStyle<'a>
        = &'a TStyle
    where
        Self: 'a;
    type CustomIdent = Arc<str>;
    fn get_core_container_style(&self, n: NodeId) -> &TStyle {
        &self.boxes[ix(n)].ts
    }
    fn resolve_calc_value(&self, p: *const (), basis: f32) -> f32 {
        resolve_calc(p, basis)
    }
    fn set_unrounded_layout(&mut self, n: NodeId, l: &taffy::Layout) {
        self.boxes[ix(n)].layout = *l;
    }
    fn compute_child_layout(&mut self, n: NodeId, inputs: LayoutInput) -> LayoutOutput {
        self.compute(n, inputs, None)
    }
}

impl LayoutContainingBlock for Tree<'_> {
    type OofItemStyle<'a>
        = &'a TStyle
    where
        Self: 'a;
    fn get_oof_item_style(&self, n: NodeId) -> &TStyle {
        &self.boxes[ix(n)].ts
    }
    fn clear_hoisted_children(&mut self, n: NodeId) {
        self.boxes[ix(n)].hoisted.clear();
    }
    fn add_hoisted_children(&mut self, n: NodeId, list: &[NodeId]) {
        let h = &mut self.boxes[ix(n)].hoisted;
        h.extend(list.iter().map(|i| ix(*i)));
    }
    fn get_detailed_layout_info(&self, n: NodeId) -> &taffy::DetailedLayoutInfo<Arc<str>> {
        &self.boxes[ix(n)].grid
    }
}

impl LayoutBlockContainer for Tree<'_> {
    type BlockContainerStyle<'a>
        = &'a TStyle
    where
        Self: 'a;
    type BlockItemStyle<'a>
        = &'a TStyle
    where
        Self: 'a;
    fn get_block_container_style(&self, n: NodeId) -> &TStyle {
        &self.boxes[ix(n)].ts
    }
    fn get_block_child_style(&self, n: NodeId) -> &TStyle {
        &self.boxes[ix(n)].ts
    }
    fn compute_block_child_layout(&mut self, n: NodeId, inputs: LayoutInput, ctx: Option<&mut BlockContext<'_>>) -> LayoutOutput {
        self.compute(n, inputs, ctx)
    }
}

impl LayoutFlexboxContainer for Tree<'_> {
    type FlexboxContainerStyle<'a>
        = &'a TStyle
    where
        Self: 'a;
    type FlexboxItemStyle<'a>
        = &'a TStyle
    where
        Self: 'a;
    fn get_flexbox_container_style(&self, n: NodeId) -> &TStyle {
        &self.boxes[ix(n)].ts
    }
    fn get_flexbox_child_style(&self, n: NodeId) -> &TStyle {
        &self.boxes[ix(n)].ts
    }
}

impl LayoutGridContainer for Tree<'_> {
    type GridContainerStyle<'a>
        = &'a TStyle
    where
        Self: 'a;
    type GridItemStyle<'a>
        = &'a TStyle
    where
        Self: 'a;
    fn get_grid_container_style(&self, n: NodeId) -> &TStyle {
        &self.boxes[ix(n)].ts
    }
    fn get_grid_child_style(&self, n: NodeId) -> &TStyle {
        &self.boxes[ix(n)].ts
    }
    fn set_detailed_grid_info(&mut self, n: NodeId, info: taffy::DetailedGridInfo<Arc<str>>) {
        self.boxes[ix(n)].grid = taffy::DetailedLayoutInfo::Grid(Box::new(info));
    }
}

// ---------------------------------------------------------------- места на экране

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn cut(&self, o: &R) -> R {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        R { x, y, w: (self.right().min(o.right()) - x).max(0.0), h: (self.bottom().min(o.bottom()) - y).max(0.0) }
    }
    pub fn join(&self, o: &R) -> R {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        R { x, y, w: self.right().max(o.right()) - x, h: self.bottom().max(o.bottom()) - y }
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
    /// Меньше на ширины сторон: верх, право, низ, лево.
    pub fn inset(&self, e: [f32; 4]) -> R {
        R { x: self.x + e[3], y: self.y + e[0], w: (self.w - e[1] - e[3]).max(0.0), h: (self.h - e[0] - e[2]).max(0.0) }
    }
}

/// Рамка вокруг повёрнутого прямоугольника.
pub fn bounds(m: &crate::value::Affine, r: &R) -> R {
    let p = [m.at(r.x, r.y), m.at(r.right(), r.y), m.at(r.right(), r.bottom()), m.at(r.x, r.bottom())];
    let min = |f: fn(&(f32, f32)) -> f32| p.iter().map(f).fold(f32::MAX, f32::min);
    let max = |f: fn(&(f32, f32)) -> f32| p.iter().map(f).fold(f32::MIN, f32::max);
    let (x, y) = (min(|p| p.0), min(|p| p.1));
    R { x, y, w: max(|p| p.0) - x, h: max(|p| p.1) - y }
}

impl Layout {
    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }
    pub fn border_box(&self, b: usize) -> R {
        let b = &self.boxes[b];
        R { x: b.x, y: b.y, w: b.layout.size.width, h: b.layout.size.height }
    }
    pub fn padding_box(&self, b: usize) -> R {
        let l = &self.boxes[b].layout.border;
        self.border_box(b).inset([l.top, l.right, l.bottom, l.left])
    }
    pub fn content_box(&self, b: usize) -> R {
        let l = &self.boxes[b].layout.padding;
        self.padding_box(b).inset([l.top, l.right, l.bottom, l.left])
    }
    /// Рамка элемента: коробка или область вокруг всех его строчных частей.
    pub fn rect(&self, id: Id) -> Option<R> {
        if let Some(b) = self.of.get(id as usize).filter(|b| **b != NO_BOX) {
            return Some(self.border_box(*b));
        }
        let (b, s) = *self.spans.get(&id)?;
        let BoxKind::Lines(f) = &self.boxes[b].kind else { return None };
        let (ox, oy) = self.boxes[b].inner;
        let parts = f.span_parts.iter().filter(|p| p.span == s).map(|p| R { x: ox + p.x, y: oy + p.y, w: p.w, h: p.h });
        parts.reduce(|a, b| a.join(&b))
    }
    /// Куски текста узла по строкам.
    pub fn text_rects(&self, id: Id) -> Vec<R> {
        let Some((b, list)) = self.texts.get(&id) else { return vec![] };
        let BoxKind::Lines(f) = &self.boxes[*b].kind else { return vec![] };
        let (ox, oy) = self.boxes[*b].inner;
        let part = |p: &crate::inline::TextPart| {
            let m = f.texts[p.text as usize].metrics;
            R { x: ox + p.x, y: oy + p.baseline - m.ascent, w: p.w, h: m.ascent + m.descent }
        };
        f.parts.iter().filter(|p| list.contains(&p.text)).map(part).collect()
    }
    /// Коробка, в которой стоит элемент: своя или со строками вокруг.
    pub fn box_of(&self, id: Id) -> Option<usize> {
        match self.of.get(id as usize) {
            Some(b) if *b != NO_BOX => Some(*b),
            _ => self.spans.get(&id).map(|s| s.0),
        }
    }
    /// Размер содержимого для прокрутки, не меньше поля элемента.
    pub fn scroll_size(&self, b: usize) -> (f32, f32) {
        self.boxes[b].scroll
    }
    /// Правый и нижний край всего, что выходит за коробку, от её угла.
    fn reach(&self, b: usize) -> R {
        let x = &self.boxes[b];
        let mut r = R { x: 0.0, y: 0.0, w: x.layout.size.width, h: x.layout.size.height };
        if !x.css.clips() && !matches!(x.kind, BoxKind::Control(..)) {
            r = self.reach_inside(b, r);
        }
        if x.css.transform.is_empty() {
            return r;
        }
        let m = crate::paint::matrix(&x.css, &R { x: 0.0, y: 0.0, w: x.layout.size.width, h: x.layout.size.height });
        bounds(&m, &r)
    }
    fn reach_inside(&self, b: usize, mut r: R) -> R {
        let x = &self.boxes[b];
        for &c in x.children.iter().filter(|c| !is_absolute(&self.boxes[**c].css)).chain(&x.hoisted) {
            let (at, o) = (self.boxes[c].layout.location, self.reach(c));
            r = r.join(&R { x: o.x + at.x, y: o.y + at.y, ..o });
        }
        if let BoxKind::Lines(f) = &x.kind {
            for p in &f.parts {
                let m = f.texts[p.text as usize].metrics;
                r = r.join(&R { x: p.x, y: p.baseline - m.ascent, w: p.w, h: m.ascent + m.descent });
            }
        }
        r
    }
    fn measure_scroll(&mut self, b: usize) {
        let x = &self.boxes[b];
        let l = &x.layout;
        let (left, top) = (l.border.left, l.border.top);
        let inner = (l.size.width - left - l.border.right, l.size.height - top - l.border.bottom);
        // Содержимое в потоке вместе со своими отступами и отступом области.
        let (mut right, mut bottom) = (0.0f32, 0.0f32);
        for c in x.children.iter().map(|c| &self.boxes[*c]).filter(|c| !is_absolute(&c.css)) {
            // Сдвиг `position: relative` в поток не входит.
            let (dx, dy) = if c.css.position == Position::Relative { crate::inline::relative(&c.css, inner.0) } else { (0.0, 0.0) };
            let c = &c.layout;
            right = right.max(c.location.x - dx + c.size.width + c.margin.right);
            bottom = bottom.max(c.location.y - dy + c.size.height + c.margin.bottom);
        }
        if let BoxKind::Lines(f) = &x.kind {
            right = f.parts.iter().map(|p| p.x + p.w).fold(right, f32::max);
            bottom = f.lines.iter().map(|l| l.top + l.height).fold(bottom, f32::max);
        }
        let (right, bottom) = (right + l.padding.right, bottom + l.padding.bottom);
        let r = self.reach_inside(b, R { x: 0.0, y: 0.0, w: right, h: bottom });
        self.boxes[b].scroll = ((r.right() - left).max(inner.0), (r.bottom() - top).max(inner.1));
    }

    /// Докуда рисует сама коробка, без содержимого. Ошибается только в большую сторону.
    pub(crate) fn own_ink(&self, b: usize) -> R {
        let x = &self.boxes[b];
        let far = |s: &Style| {
            let shadow = |s: &crate::value::Shadow| s.x.or0(0.0).abs().max(s.y.or0(0.0).abs()) + s.spread.or0(0.0).abs() + 1.5 * s.blur.or0(0.0).max(0.0);
            let shadows = s.box_shadow.iter().chain(s.text_shadow.iter()).map(shadow).fold(0f32, f32::max);
            shadows + s.outline_width.or0(0.0) + s.outline_offset.or0(0.0).abs() + 2.0
        };
        let mut r = self.border_box(b);
        let mut by = far(&x.css);
        if let BoxKind::Lines(f) = &x.kind {
            // Глифы и строчные рамки выступают за строку, а сама строка за коробку.
            let ink = |s: &Style| far(s) + 3.0 * s.fs();
            by = f.texts.iter().map(|t| ink(&t.css)).chain(f.spans.iter().map(|s| ink(&s.css) + r.h)).fold(by.max(ink(&f.css)), f32::max);
            for p in &f.parts {
                r = r.join(&R { x: x.inner.0 + p.x, y: r.y, w: p.w, h: r.h });
            }
        }
        R { x: r.x - by, y: r.y - by, w: r.w + 2.0 * by, h: r.h + 2.0 * by }
    }
    /// Пересчитывает `ink`: после раскладки и смены стилей.
    pub(crate) fn measure_ink(&mut self) {
        let mut ink = vec![None; self.boxes.len()];
        if !self.is_empty() {
            self.ink_of(self.root, &mut ink);
        }
        self.ink = ink;
        let place = |c: usize| self.ink(c).map(|r| (r.y, r.bottom()));
        self.ordered = self.boxes.iter().map(|b| {
            let all = &b.children;
            all.len() > 16 && all.iter().all(|c| place(*c).is_some()) && all.windows(2).all(|w| {
                let (a, b) = (place(w[0]), place(w[1]));
                a.map(|p| p.0) <= b.map(|p| p.0) && a.map(|p| p.1) <= b.map(|p| p.1)
            })
        }).collect();
    }
    /// Дети коробки, которые могут попасть между `top` и `bottom`.
    pub(crate) fn between(&self, b: usize, top: f32, bottom: f32) -> &[usize] {
        let all = &self.boxes[b].children[..];
        if !self.ordered.get(b).is_some_and(|o| *o) {
            return all;
        }
        // Точка запаса на округление далёких координат.
        let from = all.partition_point(|c| self.ink(*c).is_some_and(|r| r.bottom() < top - 1.0));
        let to = all.partition_point(|c| self.ink(*c).is_some_and(|r| r.y <= bottom + 1.0));
        &all[from..to.max(from)]
    }
    fn ink_of(&self, b: usize, out: &mut [Option<R>]) -> Option<R> {
        let x = &self.boxes[b];
        let inside = x.children.iter().map(|c| self.ink_of(*c, out)).collect::<Vec<_>>();
        // Такая коробка двигается не вместе с родителем.
        let free = !matches!(x.css.position, Position::Static | Position::Relative) || !x.css.transform.is_empty();
        let own = self.own_ink(b);
        let all = inside.into_iter().zip(&x.children).try_fold(own, |a, (r, c)| {
            let (r, c) = (r?, &self.boxes[*c]);
            Some(a.join(&R { x: r.x + c.x, y: r.y + c.y, ..r }))
        });
        let all = all.map(|a| if x.css.scrolls() { own } else { a }).filter(|_| !free);
        out[b] = all.map(|a| R { x: a.x - x.x, y: a.y - x.y, ..a });
        out[b]
    }
    /// Место на экране, куда рисует коробка со всем содержимым.
    pub(crate) fn ink(&self, b: usize) -> Option<R> {
        let (r, x) = ((*self.ink.get(b)?)?, &self.boxes[b]);
        Some(R { x: r.x + x.x, y: r.y + x.y, ..r })
    }

    /// Ставит коробки на места: позиции родителей, прокрутка и sticky.
    /// `ratio` — точек экрана в пикселе. Прокрутка рисуется целыми точками:
    /// иначе каждый элемент округлялся бы сам и соседи дрожали бы вразнобой.
    pub fn locate(&mut self, dom: &mut Dom, ratio: f32) {
        if self.is_empty() {
            return;
        }
        if self.steps.is_empty() {
            let mut steps = Vec::with_capacity(self.boxes.len());
            self.plan(self.root, NO_BOX, &mut steps);
            self.steps = steps;
        }
        let steps = std::mem::take(&mut self.steps);
        for s in &steps {
            self.place(dom, s, ratio);
        }
        self.steps = steps;
    }

    /// Порядок расстановки: родитель раньше детей. Между раскладками он не
    /// меняется, поэтому прокрутка не обходит дерево и стили заново.
    fn plan(&self, b: usize, anchor: usize, out: &mut Vec<Step>) {
        let x = &self.boxes[b];
        out.push(Step {
            b,
            anchor,
            at: (x.layout.location.x, x.layout.location.y),
            sticky: x.css.position == Position::Sticky,
            scrolls: x.node != NONE && x.css.scrolls() && !matches!(x.kind, BoxKind::Control(..)),
        });
        for c in x.children.iter().filter(|c| !is_absolute(&self.boxes[**c].css)).chain(&x.hoisted) {
            self.plan(*c, b, out);
        }
    }

    fn place(&mut self, dom: &mut Dom, s: &Step, ratio: f32) {
        let (b, anchor) = (s.b, s.anchor);
        let (ox, oy) = if anchor == NO_BOX { (0.0, 0.0) } else { self.boxes[anchor].inner };
        let (mut x, mut y) = (ox + s.at.0, oy + s.at.1);
        self.boxes[b].anchor = anchor;
        if s.sticky {
            let (dx, dy) = self.sticky(b, anchor, x, y);
            x += dx;
            y += dy;
        }
        self.boxes[b].x = x;
        self.boxes[b].y = y;
        let mut scroll = (0.0, 0.0);
        if s.scrolls {
            let (w, h) = self.scroll_size(b);
            let p = self.padding_box(b);
            if let Some(e) = dom.elem_mut(self.boxes[b].node) {
                e.scroll.0 = e.scroll.0.clamp(0.0, (w - p.w).max(0.0));
                e.scroll.1 = e.scroll.1.clamp(0.0, (h - p.h).max(0.0));
                let whole = |v: f32| (v * ratio).round() / ratio;
                scroll = (whole(e.scroll.0), whole(e.scroll.1));
            }
        }
        self.boxes[b].inner = (x - scroll.0, y - scroll.1);
    }

    /// Сдвиг sticky: держит элемент у края прокрутки, но внутри родителя.
    fn sticky(&self, b: usize, anchor: usize, x: f32, y: f32) -> (f32, f32) {
        let mut s = anchor;
        while s != NO_BOX && !self.boxes[s].css.scrolls() {
            s = self.boxes[s].anchor;
        }
        if anchor == NO_BOX {
            return (0.0, 0.0);
        }
        let port = if s == NO_BOX { self.border_box(self.root) } else { self.padding_box(s) };
        let css = &self.boxes[b].css;
        let l = &self.boxes[b].layout;
        // Содержащий блок уже сдвинут прокруткой, если прокручивается не он сам.
        let mut hold = self.content_box(anchor);
        if s == anchor {
            let (w, h) = self.scroll_size(anchor);
            let (sx, sy) = (x - self.boxes[anchor].x - l.location.x, y - self.boxes[anchor].y - l.location.y);
            hold = R { x: hold.x + sx, y: hold.y + sy, w: w.max(hold.w), h: h.max(hold.h) };
        }
        let axis = |at: f32, size: f32, lo: Option<f32>, hi: Option<f32>, p0: f32, p1: f32, h0: f32, h1: f32| {
            let mut d = 0.0f32;
            if let Some(hi) = hi {
                d = d.min(p1 - hi - (at + size)).max(h0 - at).min(0.0);
            }
            if let Some(lo) = lo {
                d = d.max((p0 + lo - at).min(h1 - (at + size)).max(0.0));
            }
            d
        };
        let m = &l.margin;
        (
            axis(x, l.size.width, css.left.get(port.w), css.right.get(port.w), port.x, port.right(), hold.x + m.left, hold.right() - m.right),
            axis(y, l.size.height, css.top.get(port.h), css.bottom.get(port.h), port.y, port.bottom(), hold.y + m.top, hold.bottom() - m.bottom),
        )
    }
}

//! Свойства CSS: таблица, вычисленный стиль, разбор значений.
use crate::easing::Easing;
use crate::keywords;
use crate::token::{Tok, S};
pub use crate::value::LineHeight;
use crate::value::*;
use std::collections::BTreeMap;
use std::sync::Arc;

keywords!(Display { Inline = "inline", Block = "block", InlineBlock = "inline-block", Flex = "flex", InlineFlex = "inline-flex",
    Grid = "grid", InlineGrid = "inline-grid", FlowRoot = "flow-root", Contents = "contents", None = "none" });
keywords!(BoxSizing { ContentBox = "content-box", BorderBox = "border-box" });
keywords!(BorderStyle { None = "none", Hidden = "hidden", Dotted = "dotted", Dashed = "dashed", Solid = "solid", Double = "double",
    Groove = "groove", Ridge = "ridge", Inset = "inset", Outset = "outset" });
keywords!(FlexDirection { Row = "row", RowReverse = "row-reverse", Column = "column", ColumnReverse = "column-reverse" });
keywords!(FlexWrap { NoWrap = "nowrap", Wrap = "wrap", WrapReverse = "wrap-reverse" });
keywords!(Position { Static = "static", Relative = "relative", Absolute = "absolute", Fixed = "fixed", Sticky = "sticky" });
keywords!(Overflow { Visible = "visible", Hidden = "hidden", Clip = "clip", Scroll = "scroll", Auto = "auto" });
keywords!(TextAlign { Start = "start", End = "end", Left = "left", Right = "right", Center = "center", Justify = "justify" });
keywords!(WhiteSpace { Normal = "normal", NoWrap = "nowrap", Pre = "pre", PreWrap = "pre-wrap", PreLine = "pre-line" });
keywords!(TextOverflow { Clip = "clip", Ellipsis = "ellipsis" });
keywords!(FontStyle { Normal = "normal", Italic = "italic", Oblique = "oblique" });
keywords!(PointerEvents { Auto = "auto", None = "none" });
keywords!(UserSelect { Auto = "auto", Text = "text", All = "all", None = "none" });
keywords!(Visibility { Visible = "visible", Hidden = "hidden", Collapse = "collapse" });
keywords!(TextTransform { None = "none", Uppercase = "uppercase", Lowercase = "lowercase", Capitalize = "capitalize" });
keywords!(ObjectFit { Fill = "fill", Contain = "contain", Cover = "cover", None = "none", ScaleDown = "scale-down" });
keywords!(Cursor { Auto = "auto", Default = "default", Pointer = "pointer", Text = "text", Move = "move", NotAllowed = "not-allowed",
    Grab = "grab", Grabbing = "grabbing", Crosshair = "crosshair", Wait = "wait", Help = "help", None = "none" });
keywords!(FloatSide { None = "none", Left = "left", Right = "right" });
keywords!(Clear { None = "none", Left = "left", Right = "right", Both = "both" });
keywords!(AnimDirection { Normal = "normal", Reverse = "reverse", Alternate = "alternate", AlternateReverse = "alternate-reverse" });
keywords!(FillMode { None = "none", Forwards = "forwards", Backwards = "backwards", Both = "both" });
keywords!(PlayState { Running = "running", Paused = "paused" });
keywords!(AlignWord { Auto = "auto", Normal = "normal", Stretch = "stretch", Start = "start", End = "end", SelfStart = "self-start",
    SelfEnd = "self-end", FlexStart = "flex-start", FlexEnd = "flex-end", Center = "center", Left = "left", Right = "right",
    Baseline = "baseline", SpaceBetween = "space-between", SpaceAround = "space-around", SpaceEvenly = "space-evenly" });

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Align {
    pub word: AlignWord,
    pub last: bool,
    pub safe: bool,
}
impl Val for Align {}
const fn align(word: AlignWord) -> Align {
    Align { word, last: false, safe: false }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VerticalAlign {
    Baseline,
    Sub,
    Super,
    Top,
    TextTop,
    Middle,
    Bottom,
    TextBottom,
    /// Подъём над базовой линией: пиксели и проценты высоты строки.
    Raise(f32, f32),
    RaiseEm(f32),
}
impl Val for VerticalAlign {
    fn resolve(&mut self, c: &Ctx) {
        if let VerticalAlign::RaiseEm(e) = *self {
            *self = VerticalAlign::Raise(e * c.em, 0.0);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Weight {
    Num(u16),
    Bolder,
    Lighter,
}
impl Val for Weight {
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        match (self, to) {
            (Weight::Num(a), Weight::Num(b)) => Some(Weight::Num(mix(*a as f32, *b as f32, t).round() as u16)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Nav {
    Auto,
    Id(Arc<str>),
}
impl Val for Nav {}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Normal,
    None,
    Text(Arc<str>),
}
impl Val for Content {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextDecoration {
    pub under: bool,
    pub over: bool,
    pub through: bool,
}
impl Val for TextDecoration {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Repeat {
    pub x: bool,
    pub y: bool,
}
impl Val for Repeat {}

#[derive(Clone, Debug, PartialEq)]
pub enum Breadth {
    Auto,
    MinContent,
    MaxContent,
    Fr(f32),
    Len(Len),
    FitContent(Len),
}
impl Breadth {
    fn resolve(&mut self, c: &Ctx) {
        if let Breadth::Len(l) | Breadth::FitContent(l) = self {
            l.resolve(c);
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Track(pub Breadth, pub Breadth);
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RepeatCount {
    Count(u16),
    Fill,
    Fit,
}
#[derive(Clone, Debug, PartialEq)]
pub enum TrackItem {
    One(Track),
    Repeat(RepeatCount, Vec<Track>),
}
pub type Tracks = Arc<Vec<TrackItem>>;
impl Val for Tracks {
    fn resolve(&mut self, c: &Ctx) {
        if self.is_empty() {
            return;
        }
        for item in Arc::make_mut(self) {
            let list = match item {
                TrackItem::One(t) => std::slice::from_mut(t),
                TrackItem::Repeat(_, v) => v,
            };
            for t in list {
                t.0.resolve(c);
                t.1.resolve(c);
            }
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum GridLine {
    Auto,
    Line(i16),
    Span(u16),
    Name(Arc<str>),
}
impl Val for GridLine {}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridFlow {
    pub column: bool,
    pub dense: bool,
}
impl Val for GridFlow {}
pub type Areas = Arc<Vec<Vec<Arc<str>>>>;
impl Val for Areas {}
impl Val for Arc<Vec<Arc<str>>> {}
impl Val for Arc<Vec<f32>> {}
impl Val for Arc<Vec<Easing>> {}
impl Val for Arc<Vec<AnimDirection>> {}
impl Val for Arc<Vec<FillMode>> {}
impl Val for Arc<Vec<PlayState>> {}

#[derive(Clone, Debug, PartialEq)]
pub enum Transited {
    All,
    One(Prop),
    /// Свойство, которого библиотека не знает: место в списке занято.
    Unknown(Arc<str>),
}
pub type TransitedList = Arc<Vec<Transited>>;
impl Val for TransitedList {}

/// Таблица свойств: вариант, имя, поле, тип, начальное значение,
/// наследуется ли, влияет ли на раскладку, разбор.
macro_rules! properties {
    ($($var:ident $css:literal $field:ident : $ty:ty = $init:expr, $inh:literal, $layout:literal, $parse:expr;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Prop { $($var),* }

        /// Значение одного свойства.
        #[derive(Clone, Debug, PartialEq)]
        pub enum Set { $($var($ty)),* }

        /// Вычисленный стиль элемента.
        #[derive(Clone, Debug, PartialEq)]
        pub struct Style { $(pub $field: $ty,)* pub vars: Vars, /// Точек экрана на пиксель.
 pub ratio: f32 }

        impl Prop {
            pub const ALL: &'static [Prop] = &[$(Prop::$var),*];
            pub fn name(self) -> &'static str { match self { $(Prop::$var => $css),* } }
            pub fn find(name: &str) -> Option<Prop> {
                $(if name.eq_ignore_ascii_case($css) { return Some(Prop::$var); })*
                None
            }
            pub fn inherited(self) -> bool { match self { $(Prop::$var => $inh),* } }
            pub fn parse(self, s: &mut S) -> Option<Set> {
                match self { $(Prop::$var => {
                    let f: fn(&mut S) -> Option<$ty> = $parse;
                    f(s).map(Set::$var)
                }),* }
            }
        }
        impl Set {
            pub fn prop(&self) -> Prop { match self { $(Set::$var(_) => Prop::$var),* } }
            pub fn resolve(&mut self, c: &Ctx) { match self { $(Set::$var(v) => v.resolve(c)),* } }
            pub fn lerp(&self, to: &Set, t: f32) -> Option<Set> {
                match (self, to) {
                    $((Set::$var(a), Set::$var(b)) => a.lerp(b, t).map(Set::$var),)*
                    _ => None,
                }
            }
        }
        impl Style {
            pub fn initial() -> Style { Style { $($field: $init,)* vars: Vars::default(), ratio: 1.0 } }
            /// Начальный стиль ребёнка: унаследованные поля от родителя.
            pub fn inherit(parent: &Style) -> Style {
                let i = INITIAL.get_or_init(Style::initial);
                Style { $($field: if $inh { parent.$field.clone() } else { i.$field.clone() },)* vars: parent.vars.clone(), ratio: parent.ratio }
            }
            /// Общий начальный стиль: элемент держит его, пока не прошёл каскад.
            pub fn first() -> Arc<Style> {
                static FIRST: std::sync::OnceLock<Arc<Style>> = std::sync::OnceLock::new();
                FIRST.get_or_init(|| Arc::new(Style::initial())).clone()
            }
            pub fn get(&self, p: Prop) -> Set { match p { $(Prop::$var => Set::$var(self.$field.clone())),* } }
            pub fn set(&mut self, v: Set) { match v { $(Set::$var(v) => self.$field = v),* } }
            pub fn same(&self, o: &Style, p: Prop) -> bool { match p { $(Prop::$var => self.$field == o.$field),* } }
            /// Одинакова ли раскладка у двух стилей.
            pub fn same_layout(&self, o: &Style) -> bool { true $(&& (!$layout || self.$field == o.$field))* }
        }
    };
}
static INITIAL: std::sync::OnceLock<Style> = std::sync::OnceLock::new();
pub type Vars = Arc<BTreeMap<Arc<str>, Arc<Vec<Tok>>>>;

/// Имя звука, который играет приложение.
pub type Sound = Option<Arc<str>>;

type Names = Arc<Vec<Arc<str>>>;

properties! {
    FontSize "font-size" font_size: Len = Len::px(16.0), true, true, font_size;
    Color "color" color: Color = Color::Rgba(Rgba::BLACK), true, false, Color::parse;
    FontFamily "font-family" font_family: Names = Arc::default(), true, true, families;
    FontWeight "font-weight" font_weight: Weight = Weight::Num(400), true, true, weight;
    FontStyle "font-style" font_style: FontStyle = FontStyle::Normal, true, true, font_style;
    LineHeight "line-height" line_height: LineHeight = LineHeight::Normal, true, true, line_height;
    LetterSpacing "letter-spacing" letter_spacing: Len = Len::ZERO, true, true, letter_spacing;
    TextAlign "text-align" text_align: TextAlign = TextAlign::Start, true, true, TextAlign::parse;
    WhiteSpace "white-space" white_space: WhiteSpace = WhiteSpace::Normal, true, true, WhiteSpace::parse;
    TextOverflow "text-overflow" text_overflow: TextOverflow = TextOverflow::Clip, false, true, TextOverflow::parse;
    TextShadow "text-shadow" text_shadow: Shadows = Arc::default(), true, false, |s| shadows(s, true);
    PointerEvents "pointer-events" pointer_events: PointerEvents = PointerEvents::Auto, true, false, PointerEvents::parse;
    OverflowX "overflow-x" overflow_x: Overflow = Overflow::Visible, false, true, Overflow::parse;
    OverflowY "overflow-y" overflow_y: Overflow = Overflow::Visible, false, true, Overflow::parse;
    Display "display" display: Display = Display::Inline, false, true, Display::parse;
    BoxSizing "box-sizing" box_sizing: BoxSizing = BoxSizing::ContentBox, false, true, BoxSizing::parse;
    Width "width" width: Len = Len::Auto, false, true, size;
    Height "height" height: Len = Len::Auto, false, true, size;
    MinWidth "min-width" min_width: Len = Len::Auto, false, true, size;
    MinHeight "min-height" min_height: Len = Len::Auto, false, true, size;
    MaxWidth "max-width" max_width: Len = Len::Nothing, false, true, max_size;
    MaxHeight "max-height" max_height: Len = Len::Nothing, false, true, max_size;
    MarginTop "margin-top" margin_top: Len = Len::ZERO, false, true, len_auto;
    MarginRight "margin-right" margin_right: Len = Len::ZERO, false, true, len_auto;
    MarginBottom "margin-bottom" margin_bottom: Len = Len::ZERO, false, true, len_auto;
    MarginLeft "margin-left" margin_left: Len = Len::ZERO, false, true, len_auto;
    PaddingTop "padding-top" padding_top: Len = Len::ZERO, false, true, Len::parse_positive;
    PaddingRight "padding-right" padding_right: Len = Len::ZERO, false, true, Len::parse_positive;
    PaddingBottom "padding-bottom" padding_bottom: Len = Len::ZERO, false, true, Len::parse_positive;
    PaddingLeft "padding-left" padding_left: Len = Len::ZERO, false, true, Len::parse_positive;
    BorderTopWidth "border-top-width" border_top_width: Len = Len::px(3.0), false, true, border_width;
    BorderRightWidth "border-right-width" border_right_width: Len = Len::px(3.0), false, true, border_width;
    BorderBottomWidth "border-bottom-width" border_bottom_width: Len = Len::px(3.0), false, true, border_width;
    BorderLeftWidth "border-left-width" border_left_width: Len = Len::px(3.0), false, true, border_width;
    BorderTopStyle "border-top-style" border_top_style: BorderStyle = BorderStyle::None, false, true, BorderStyle::parse;
    BorderRightStyle "border-right-style" border_right_style: BorderStyle = BorderStyle::None, false, true, BorderStyle::parse;
    BorderBottomStyle "border-bottom-style" border_bottom_style: BorderStyle = BorderStyle::None, false, true, BorderStyle::parse;
    BorderLeftStyle "border-left-style" border_left_style: BorderStyle = BorderStyle::None, false, true, BorderStyle::parse;
    BorderTopColor "border-top-color" border_top_color: Color = Color::Current, false, false, Color::parse;
    BorderRightColor "border-right-color" border_right_color: Color = Color::Current, false, false, Color::parse;
    BorderBottomColor "border-bottom-color" border_bottom_color: Color = Color::Current, false, false, Color::parse;
    BorderLeftColor "border-left-color" border_left_color: Color = Color::Current, false, false, Color::parse;
    FlexDirection "flex-direction" flex_direction: FlexDirection = FlexDirection::Row, false, true, FlexDirection::parse;
    FlexWrap "flex-wrap" flex_wrap: FlexWrap = FlexWrap::NoWrap, false, true, FlexWrap::parse;
    FlexGrow "flex-grow" flex_grow: f32 = 0.0, false, true, positive;
    FlexShrink "flex-shrink" flex_shrink: f32 = 1.0, false, true, positive;
    FlexBasis "flex-basis" flex_basis: Len = Len::Auto, false, true, flex_basis;
    RowGap "row-gap" row_gap: Len = Len::Normal, false, true, gap;
    ColumnGap "column-gap" column_gap: Len = Len::Normal, false, true, gap;
    JustifyContent "justify-content" justify_content: Align = align(AlignWord::Normal), false, true, align_content;
    AlignItems "align-items" align_items: Align = align(AlignWord::Normal), false, true, align_items;
    AlignSelf "align-self" align_self: Align = align(AlignWord::Auto), false, true, align_self;
    AlignContent "align-content" align_content: Align = align(AlignWord::Normal), false, true, align_content;
    JustifyItems "justify-items" justify_items: Align = align(AlignWord::Normal), false, true, align_items;
    JustifySelf "justify-self" justify_self: Align = align(AlignWord::Auto), false, true, align_self;
    Position "position" position: Position = Position::Static, false, true, Position::parse;
    Top "top" top: Len = Len::Auto, false, true, len_auto;
    Right "right" right: Len = Len::Auto, false, true, len_auto;
    Bottom "bottom" bottom: Len = Len::Auto, false, true, len_auto;
    Left "left" left: Len = Len::Auto, false, true, len_auto;
    ZIndex "z-index" z_index: Option<i32> = None, false, false, z_index;
    BackgroundColor "background-color" background_color: Color = Color::Rgba(Rgba::CLEAR), false, false, Color::parse;
    AccentColor "accent-color" accent_color: Option<Color> = None, true, false, |s| if s.word("auto") { Some(None) } else { Color::parse(s).map(Some) };
    NavUp "-rk-nav-up" nav_up: Nav = Nav::Auto, false, false, nav;
    NavDown "-rk-nav-down" nav_down: Nav = Nav::Auto, false, false, nav;
    NavLeft "-rk-nav-left" nav_left: Nav = Nav::Auto, false, false, nav;
    NavRight "-rk-nav-right" nav_right: Nav = Nav::Auto, false, false, nav;
    SoundHover "-rk-sound-hover" sound_hover: Sound = None, false, false, sound;
    SoundFocus "-rk-sound-focus" sound_focus: Sound = None, false, false, sound;
    SoundPress "-rk-sound-press" sound_press: Sound = None, false, false, sound;
    SoundClick "-rk-sound-click" sound_click: Sound = None, false, false, sound;
    SoundBack "-rk-sound-back" sound_back: Sound = None, false, false, sound;
    SoundInput "-rk-sound-input" sound_input: Sound = None, false, false, sound;
    RadiusTopLeft "border-top-left-radius" radius_tl: (Len, Len) = (Len::ZERO, Len::ZERO), false, false, radius;
    RadiusTopRight "border-top-right-radius" radius_tr: (Len, Len) = (Len::ZERO, Len::ZERO), false, false, radius;
    RadiusBottomRight "border-bottom-right-radius" radius_br: (Len, Len) = (Len::ZERO, Len::ZERO), false, false, radius;
    RadiusBottomLeft "border-bottom-left-radius" radius_bl: (Len, Len) = (Len::ZERO, Len::ZERO), false, false, radius;
    BoxShadow "box-shadow" box_shadow: Shadows = Arc::default(), false, false, |s| shadows(s, false);
    BackgroundImage "background-image" background_image: Arc<Image> = Arc::new(Image::None), false, false, |s| Image::parse(s).map(Arc::new);
    Opacity "opacity" opacity: f32 = 1.0, false, false, opacity;
    Transform "transform" transform: Transform = Arc::default(), false, false, transform;
    TransformOrigin "transform-origin" transform_origin: (Len, Len) = (Len::pct(50.0), Len::pct(50.0)), false, false, position;
    BackgroundSize "background-size" background_size: BgSize = BgSize::Size(Len::Auto, Len::Auto), false, false, BgSize::parse;
    BackgroundPosition "background-position" background_position: (Len, Len) = (Len::ZERO, Len::ZERO), false, false, position;
    BackgroundRepeat "background-repeat" background_repeat: Repeat = Repeat { x: true, y: true }, false, false, repeat;
    NineSlice "-rk-nine-slice" nine_slice: Option<Arc<NineSlice>> = None, false, false, nine_slice;
    TransitionProperty "transition-property" transition_property: TransitedList = Arc::new(vec![Transited::All]), false, false, transited;
    TransitionDuration "transition-duration" transition_duration: Arc<Vec<f32>> = Arc::new(vec![0.0]), false, false, |s| list(s, |s| time(s).filter(|t| *t >= 0.0));
    TransitionTiming "transition-timing-function" transition_timing: Arc<Vec<Easing>> = Arc::new(vec![Easing::EASE]), false, false, |s| list(s, Easing::parse);
    TransitionDelay "transition-delay" transition_delay: Arc<Vec<f32>> = Arc::new(vec![0.0]), false, false, |s| list(s, time);
    AnimationName "animation-name" animation_name: Names = Arc::default(), false, false, animation_names;
    AnimationDuration "animation-duration" animation_duration: Arc<Vec<f32>> = Arc::new(vec![0.0]), false, false, |s| list(s, |s| time(s).filter(|t| *t >= 0.0));
    AnimationTiming "animation-timing-function" animation_timing: Arc<Vec<Easing>> = Arc::new(vec![Easing::EASE]), false, false, |s| list(s, Easing::parse);
    AnimationDelay "animation-delay" animation_delay: Arc<Vec<f32>> = Arc::new(vec![0.0]), false, false, |s| list(s, time);
    AnimationCount "animation-iteration-count" animation_count: Arc<Vec<f32>> = Arc::new(vec![1.0]), false, false, |s| list(s, count);
    AnimationDirection "animation-direction" animation_direction: Arc<Vec<AnimDirection>> = Arc::new(vec![AnimDirection::Normal]), false, false, |s| list(s, AnimDirection::parse);
    AnimationFill "animation-fill-mode" animation_fill: Arc<Vec<FillMode>> = Arc::new(vec![FillMode::None]), false, false, |s| list(s, FillMode::parse);
    AnimationPlay "animation-play-state" animation_play: Arc<Vec<PlayState>> = Arc::new(vec![PlayState::Running]), false, false, |s| list(s, PlayState::parse);
    Visibility "visibility" visibility: Visibility = Visibility::Visible, true, false, Visibility::parse;
    TextTransform "text-transform" text_transform: TextTransform = TextTransform::None, true, true, TextTransform::parse;
    ObjectFit "object-fit" object_fit: ObjectFit = ObjectFit::Fill, false, false, ObjectFit::parse;
    Cursor "cursor" cursor: Cursor = Cursor::Auto, true, false, cursor;
    UserSelect "user-select" user_select: UserSelect = UserSelect::Auto, true, false, UserSelect::parse;
    Order "order" order: i32 = 0, false, true, integer;
    AspectRatio "aspect-ratio" aspect_ratio: Option<f32> = None, false, true, aspect;
    TextDecoration "text-decoration-line" text_decoration: TextDecoration = NO_DECORATION, false, false, decoration;
    OutlineWidth "outline-width" outline_width: Len = Len::px(3.0), false, false, border_width;
    OutlineStyle "outline-style" outline_style: BorderStyle = BorderStyle::None, false, false, outline_style;
    OutlineColor "outline-color" outline_color: Color = Color::Current, false, false, Color::parse;
    OutlineOffset "outline-offset" outline_offset: Len = Len::ZERO, false, false, Len::parse_length;
    GridTemplateColumns "grid-template-columns" grid_columns: Tracks = Arc::default(), false, true, tracks;
    GridTemplateRows "grid-template-rows" grid_rows: Tracks = Arc::default(), false, true, tracks;
    GridAutoColumns "grid-auto-columns" grid_auto_columns: Tracks = Arc::default(), false, true, auto_tracks;
    GridAutoRows "grid-auto-rows" grid_auto_rows: Tracks = Arc::default(), false, true, auto_tracks;
    GridAutoFlow "grid-auto-flow" grid_flow: GridFlow = GridFlow { column: false, dense: false }, false, true, grid_flow;
    GridTemplateAreas "grid-template-areas" grid_areas: Areas = Arc::default(), false, true, areas;
    GridColumnStart "grid-column-start" grid_column_start: GridLine = GridLine::Auto, false, true, grid_line;
    GridColumnEnd "grid-column-end" grid_column_end: GridLine = GridLine::Auto, false, true, grid_line;
    GridRowStart "grid-row-start" grid_row_start: GridLine = GridLine::Auto, false, true, grid_line;
    GridRowEnd "grid-row-end" grid_row_end: GridLine = GridLine::Auto, false, true, grid_line;
    Filter "filter" filter: Filter = Filter::NONE, false, false, Filter::parse;
    VerticalAlign "vertical-align" vertical_align: VerticalAlign = VerticalAlign::Baseline, false, true, vertical_align;
    Float "float" float: FloatSide = FloatSide::None, false, true, FloatSide::parse;
    Clear "clear" clear: Clear = Clear::None, false, true, Clear::parse;
    Content "content" content: Content = Content::Normal, false, true, content;
}
impl Val for Arc<Image> {
    fn resolve(&mut self, c: &Ctx) {
        if matches!(**self, Image::Linear(..) | Image::Radial { .. }) {
            Arc::make_mut(self).resolve(c);
        }
    }
}

const NO_DECORATION: TextDecoration = TextDecoration { under: false, over: false, through: false };

impl Style {
    /// Размер шрифта в пикселях.
    pub fn fs(&self) -> f32 {
        self.font_size.or0(0.0)
    }
    pub fn text_color(&self) -> Rgba {
        self.color.get(Rgba::BLACK)
    }
    pub fn weight(&self) -> u16 {
        match self.font_weight {
            Weight::Num(n) => n,
            _ => 400,
        }
    }
    /// Ширины рамок: верх, право, низ, лево. Без стиля рамки нет.
    pub fn borders(&self) -> [f32; 4] {
        let w = |s: BorderStyle, w: &Len| match s {
            BorderStyle::None | BorderStyle::Hidden => 0.0,
            _ => {
                let w = w.or0(0.0);
                // Тонкая рамка не тоньше точки экрана, остальные до целых точек вниз.
                let w = w * self.ratio;
                (if w > 0.0 && w < 1.0 { 1.0 } else { (w + 1e-3).floor() }) / self.ratio
            }
        };
        [
            w(self.border_top_style, &self.border_top_width),
            w(self.border_right_style, &self.border_right_width),
            w(self.border_bottom_style, &self.border_bottom_width),
            w(self.border_left_style, &self.border_left_width),
        ]
    }
    pub fn border_colors(&self) -> [Rgba; 4] {
        let c = self.text_color();
        [
            shade(self.border_top_style, true, self.border_top_color.get(c)),
            shade(self.border_right_style, false, self.border_right_color.get(c)),
            shade(self.border_bottom_style, false, self.border_bottom_color.get(c)),
            shade(self.border_left_style, true, self.border_left_color.get(c)),
        ]
    }
    pub fn scrolls(&self) -> bool {
        use Overflow::*;
        matches!(self.overflow_x, Hidden | Scroll | Auto) || matches!(self.overflow_y, Hidden | Scroll | Auto)
    }
    pub fn clips(&self) -> bool {
        self.scrolls() || self.overflow_x == Overflow::Clip || self.overflow_y == Overflow::Clip
    }
    pub fn wraps(&self) -> bool {
        !matches!(self.white_space, WhiteSpace::NoWrap | WhiteSpace::Pre)
    }
}

/// `inset` и `outset` темнее с двух сторон, как в браузере.
fn shade(style: BorderStyle, top_left: bool, c: Rgba) -> Rgba {
    let dark = match style {
        BorderStyle::Inset | BorderStyle::Groove => top_left,
        BorderStyle::Outset | BorderStyle::Ridge => !top_left,
        _ => false,
    };
    if !dark {
        // Чёрную рамку браузер осветляет, чтобы был виден объём.
        let light = matches!(style, BorderStyle::Inset | BorderStyle::Outset) && c.r + c.g + c.b < 0.2;
        return if light { Rgba { r: 0.3, g: 0.3, b: 0.3, a: c.a } } else { c };
    }
    Rgba { r: c.r * 2.0 / 3.0, g: c.g * 2.0 / 3.0, b: c.b * 2.0 / 3.0, a: c.a }
}

// ---------------------------------------------------------------- разбор

fn list<T>(s: &mut S, f: impl Fn(&mut S) -> Option<T>) -> Option<Arc<Vec<T>>> {
    let mut out = Vec::new();
    for mut p in s.commas() {
        out.push(f(&mut p)?);
        if !p.done() {
            return None;
        }
    }
    s.t = &[];
    Some(out.into())
}
fn count(s: &mut S) -> Option<f32> {
    if s.word("infinite") {
        Some(f32::INFINITY)
    } else {
        positive(s)
    }
}
fn font_size(s: &mut S) -> Option<Len> {
    const WORDS: &[(&str, f32)] = &[
        ("xx-small", 9.0), ("x-small", 10.0), ("small", 13.0), ("medium", 16.0), ("large", 18.0), ("x-large", 24.0),
        ("xx-large", 32.0), ("xxx-large", 48.0),
    ];
    for (w, px) in WORDS {
        if s.word(w) {
            return Some(Len::px(*px));
        }
    }
    if s.word("smaller") {
        return Some(Len::em(1.0 / 1.2));
    }
    if s.word("larger") {
        return Some(Len::em(1.2));
    }
    Len::parse_positive(s)
}
fn families(s: &mut S) -> Option<Names> {
    list(s, |s| {
        if let Some(Tok::Str(f)) = s.peek() {
            s.next();
            return Some(f.clone());
        }
        let mut words = Vec::new();
        while let Some(w) = s.ident() {
            words.push(&**w);
        }
        (!words.is_empty()).then(|| words.join(" ").into())
    })
}
fn weight(s: &mut S) -> Option<Weight> {
    for (w, v) in [
        ("normal", Weight::Num(400)),
        ("bold", Weight::Num(700)),
        ("bolder", Weight::Bolder),
        ("lighter", Weight::Lighter),
    ] {
        if s.word(w) {
            return Some(v);
        }
    }
    number(s).filter(|n| (1.0..=1000.0).contains(n)).map(|n| Weight::Num(n.round() as u16))
}
fn font_style(s: &mut S) -> Option<FontStyle> {
    let style = FontStyle::parse(s)?;
    if style == FontStyle::Oblique {
        angle(s);
    }
    Some(style)
}
fn line_height(s: &mut S) -> Option<LineHeight> {
    if s.word("normal") {
        return Some(LineHeight::Normal);
    }
    if let Some(n) = positive(s) {
        return Some(LineHeight::Num(n));
    }
    if let Some(Tok::Pct(p)) = s.peek() {
        s.next();
        return (*p >= 0.0).then(|| LineHeight::Len(Len::em(p / 100.0)));
    }
    Len::parse_positive(s).map(LineHeight::Len)
}
fn letter_spacing(s: &mut S) -> Option<Len> {
    if s.word("normal") { Some(Len::ZERO) } else { Len::parse_length(s) }
}
fn size_word(s: &mut S) -> Option<Len> {
    for (w, l) in [("min-content", Len::MinContent), ("max-content", Len::MaxContent), ("fit-content", Len::FitContent)] {
        if s.word(w) {
            return Some(l);
        }
    }
    None
}
fn size(s: &mut S) -> Option<Len> {
    if s.word("auto") { Some(Len::Auto) } else { size_word(s).or_else(|| Len::parse_positive(s)) }
}
fn max_size(s: &mut S) -> Option<Len> {
    if s.word("none") { Some(Len::Nothing) } else { size_word(s).or_else(|| Len::parse_positive(s)) }
}
fn len_auto(s: &mut S) -> Option<Len> {
    if s.word("auto") { Some(Len::Auto) } else { Len::parse(s) }
}
fn flex_basis(s: &mut S) -> Option<Len> {
    if s.word("content") { Some(Len::Content) } else { size(s) }
}
fn gap(s: &mut S) -> Option<Len> {
    if s.word("normal") { Some(Len::Normal) } else { Len::parse_positive(s) }
}
fn border_width(s: &mut S) -> Option<Len> {
    for (w, px) in [("thin", 1.0), ("medium", 3.0), ("thick", 5.0)] {
        if s.word(w) {
            return Some(Len::px(px));
        }
    }
    s.try_(|s| {
        let positive = !matches!(s.peek(), Some(Tok::Dim(n, _)) if *n < 0.0);
        Len::parse_length(s).filter(|_| positive)
    })
}
fn outline_style(s: &mut S) -> Option<BorderStyle> {
    if s.word("auto") { Some(BorderStyle::Solid) } else { BorderStyle::parse(s) }
}
fn alignment(s: &mut S, ok: fn(AlignWord) -> bool) -> Option<Align> {
    let safe = s.word("safe");
    if !safe {
        s.word("unsafe");
    }
    let last = s.word("last");
    let first = !last && s.word("first");
    let word = AlignWord::parse(s)?;
    if ((last || first) && word != AlignWord::Baseline) || !ok(word) {
        return None;
    }
    Some(Align { word, last, safe })
}
fn align_content(s: &mut S) -> Option<Align> {
    use AlignWord::*;
    alignment(s, |w| !matches!(w, Auto | SelfStart | SelfEnd))
}
fn align_items(s: &mut S) -> Option<Align> {
    use AlignWord::*;
    alignment(s, |w| !matches!(w, Auto | SpaceBetween | SpaceAround | SpaceEvenly))
}
fn align_self(s: &mut S) -> Option<Align> {
    use AlignWord::*;
    alignment(s, |w| !matches!(w, SpaceBetween | SpaceAround | SpaceEvenly))
}
fn integer(s: &mut S) -> Option<i32> {
    s.try_(|s| number(s).filter(|n| n.fract() == 0.0).map(|n| n as i32))
}
fn z_index(s: &mut S) -> Option<Option<i32>> {
    if s.word("auto") { Some(None) } else { integer(s).map(Some) }
}
fn sound(s: &mut S) -> Option<Sound> {
    if s.word("none") {
        return Some(None);
    }
    match s.next()? {
        Tok::Str(name) if !name.is_empty() => Some(Some(name.to_string().into())),
        _ => None,
    }
}
fn nav(s: &mut S) -> Option<Nav> {
    if s.word("auto") {
        return Some(Nav::Auto);
    }
    match s.next()? {
        Tok::Hash(id) => Some(Nav::Id(id.clone())),
        _ => None,
    }
}
fn radius(s: &mut S) -> Option<(Len, Len)> {
    let x = Len::parse_positive(s)?;
    let y = Len::parse_positive(s).unwrap_or_else(|| x.clone());
    Some((x, y))
}
fn opacity(s: &mut S) -> Option<f32> {
    if let Some(Tok::Pct(p)) = s.peek() {
        s.next();
        return Some((p / 100.0).clamp(0.0, 1.0));
    }
    number(s).map(|n| n.clamp(0.0, 1.0))
}
fn repeat(s: &mut S) -> Option<Repeat> {
    if s.word("repeat-x") {
        return Some(Repeat { x: true, y: false });
    }
    if s.word("repeat-y") {
        return Some(Repeat { x: false, y: true });
    }
    let one = |s: &mut S| if s.word("repeat") { Some(true) } else { s.word("no-repeat").then_some(false) };
    let x = one(s)?;
    Some(Repeat { x, y: one(s).unwrap_or(x) })
}
fn nine_slice(s: &mut S) -> Option<Option<Arc<NineSlice>>> {
    if s.word("none") {
        return Some(None);
    }
    let image = url(s)?;
    let mut v = Vec::new();
    while let Some(l) = Len::parse_length(s).or_else(|| positive(s).map(Len::px)) {
        v.push(l.get(0.0)?);
    }
    let v = four(v)?;
    Some(Some(NineSlice { image, insets: v }.into()))
}
fn four<T: Clone>(v: Vec<T>) -> Option<[T; 4]> {
    let g = |i: usize| v[i].clone();
    Some(match v.len() {
        1 => [g(0), g(0), g(0), g(0)],
        2 => [g(0), g(1), g(0), g(1)],
        3 => [g(0), g(1), g(2), g(1)],
        4 => [g(0), g(1), g(2), g(3)],
        _ => return None,
    })
}
fn transited(s: &mut S) -> Option<TransitedList> {
    if s.t.len() == 1 && s.word("none") {
        return Some(Arc::default());
    }
    let mut out = Vec::new();
    for mut p in s.commas() {
        out.extend(transited_one(&mut p)?);
        if !p.done() {
            return None;
        }
    }
    s.t = &[];
    Some(out.into())
}
fn transited_one(s: &mut S) -> Option<Vec<Transited>> {
    let name = s.ident()?;
    if ["none", "inherit", "initial", "unset"].iter().any(|w| name.eq_ignore_ascii_case(w)) {
        return None;
    }
    if name.eq_ignore_ascii_case("all") {
        return Some(vec![Transited::All]);
    }
    Some(match Prop::find(name) {
        Some(p) => vec![Transited::One(p)],
        None => match longhands(&name.to_ascii_lowercase()) {
            Some(l) => l.iter().map(|p| Transited::One(*p)).collect(),
            None => vec![Transited::Unknown(name.clone())],
        },
    })
}
fn animation_names(s: &mut S) -> Option<Names> {
    let names = list(s, animation_name)?;
    // `none` одним словом: анимаций нет.
    Some(if names.len() == 1 && names[0].is_empty() { Arc::default() } else { names })
}
fn animation_name(s: &mut S) -> Option<Arc<str>> {
    match s.next()? {
        Tok::Ident(n) if n.eq_ignore_ascii_case("none") => Some("".into()),
        Tok::Ident(n) | Tok::Str(n) => Some(n.clone()),
        _ => None,
    }
}
fn cursor(s: &mut S) -> Option<Cursor> {
    // Неизвестные имена ведут себя как обычный указатель.
    Cursor::parse(s).or_else(|| s.ident().map(|_| Cursor::Default))
}
fn aspect(s: &mut S) -> Option<Option<f32>> {
    let auto = s.word("auto");
    if auto && s.done() {
        return Some(None);
    }
    let w = positive(s)?;
    let h = if s.eat(&Tok::Delim('/')) { positive(s)? } else { 1.0 };
    if !auto {
        s.word("auto");
    }
    Some((w > 0.0 && h > 0.0).then(|| w / h))
}
fn decoration(s: &mut S) -> Option<TextDecoration> {
    let mut d = NO_DECORATION;
    if s.word("none") {
        return Some(d);
    }
    let mut any = false;
    loop {
        if s.word("underline") {
            d.under = true;
        } else if s.word("overline") {
            d.over = true;
        } else if s.word("line-through") {
            d.through = true;
        } else {
            return any.then_some(d);
        }
        any = true;
    }
}
fn vertical_align(s: &mut S) -> Option<VerticalAlign> {
    use VerticalAlign::*;
    for (w, v) in [
        ("baseline", Baseline), ("sub", Sub), ("super", Super), ("top", Top), ("text-top", TextTop), ("middle", Middle),
        ("bottom", Bottom), ("text-bottom", TextBottom),
    ] {
        if s.word(w) {
            return Some(v);
        }
    }
    match s.peek()? {
        Tok::Dim(n, u) if &**u == "em" => {
            s.next();
            Some(RaiseEm(*n))
        }
        _ => match Len::parse(s)? {
            Len::Lin { px, pct } => Some(Raise(px, pct)),
            _ => None,
        },
    }
}
fn content(s: &mut S) -> Option<Content> {
    if s.word("normal") {
        return Some(Content::Normal);
    }
    if s.word("none") {
        return Some(Content::None);
    }
    let mut out = String::new();
    let mut any = false;
    while let Some(Tok::Str(t)) = s.peek() {
        out.push_str(t);
        s.next();
        any = true;
    }
    any.then(|| Content::Text(out.into()))
}

fn breadth(s: &mut S, min: bool) -> Option<Breadth> {
    if s.word("auto") {
        return Some(Breadth::Auto);
    }
    if s.word("min-content") {
        return Some(Breadth::MinContent);
    }
    if s.word("max-content") {
        return Some(Breadth::MaxContent);
    }
    if let Some(Tok::Dim(n, u)) = s.peek() {
        if &**u == "fr" {
            s.next();
            return (!min && *n >= 0.0).then_some(Breadth::Fr(*n));
        }
    }
    Len::parse_positive(s).map(Breadth::Len)
}
fn track(s: &mut S) -> Option<Track> {
    if let Some(a) = s.func("minmax") {
        let mut p = a.commas();
        let [min, max] = &mut p[..] else { return None };
        let t = Track(breadth(min, true)?, breadth(max, false)?);
        return (min.done() && max.done()).then_some(t);
    }
    if let Some(mut a) = s.func("fit-content") {
        let l = Len::parse_positive(&mut a)?;
        return a.done().then_some(Track(Breadth::Auto, Breadth::FitContent(l)));
    }
    let b = breadth(s, false)?;
    // Одно `fr` это minmax(auto, fr).
    Some(match b {
        Breadth::Fr(_) => Track(Breadth::Auto, b),
        b => Track(b.clone(), b),
    })
}
fn track_list(s: &mut S) -> Option<Vec<Track>> {
    let mut out = Vec::new();
    while !s.done() {
        out.push(track(s)?);
    }
    (!out.is_empty()).then_some(out)
}
fn tracks(s: &mut S) -> Option<Tracks> {
    if s.word("none") {
        return Some(Arc::default());
    }
    let mut out = Vec::new();
    while !s.done() {
        if let Some(a) = s.func("repeat") {
            let mut p = a.commas();
            // В minmax() свои запятые, но они внутри скобок.
            let [n, list] = &mut p[..] else { return None };
            let count = if n.word("auto-fill") {
                RepeatCount::Fill
            } else if n.word("auto-fit") {
                RepeatCount::Fit
            } else {
                RepeatCount::Count(integer(n).filter(|n| (1..=1000).contains(n))? as u16)
            };
            out.push(TrackItem::Repeat(count, track_list(list)?));
        } else {
            out.push(TrackItem::One(track(s)?));
        }
    }
    (!out.is_empty()).then(|| out.into())
}
fn auto_tracks(s: &mut S) -> Option<Tracks> {
    track_list(s).map(|l| Arc::new(l.into_iter().map(TrackItem::One).collect()))
}
fn grid_flow(s: &mut S) -> Option<GridFlow> {
    let dense = s.word("dense");
    let row = s.word("row");
    let column = !row && s.word("column");
    let dense = dense || s.word("dense");
    (row || column || dense).then_some(GridFlow { column, dense })
}
fn areas(s: &mut S) -> Option<Areas> {
    if s.word("none") {
        return Some(Arc::default());
    }
    let mut rows: Vec<Vec<Arc<str>>> = Vec::new();
    while let Some(Tok::Str(row)) = s.peek() {
        s.next();
        let cells: Vec<Arc<str>> =
            row.split_whitespace().map(|c| if c.chars().all(|c| c == '.') { "".into() } else { c.into() }).collect();
        if cells.is_empty() || rows.first().is_some_and(|r| r.len() != cells.len()) {
            return None;
        }
        rows.push(cells);
    }
    if rows.is_empty() {
        return None;
    }
    // Каждая область должна быть прямоугольником.
    for (name, r0, r1, c0, c1) in area_rects(&rows) {
        if rows[r0..=r1].iter().any(|r| r[c0..=c1].iter().any(|c| *c != name)) {
            return None;
        }
    }
    Some(rows.into())
}
/// Имена областей и их границы: первая и последняя строка, первый и последний столбец.
pub fn area_rects(rows: &[Vec<Arc<str>>]) -> Vec<(Arc<str>, usize, usize, usize, usize)> {
    let mut out: Vec<(Arc<str>, usize, usize, usize, usize)> = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        for (c, name) in row.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
            match out.iter_mut().find(|a| a.0 == *name) {
                Some(a) => *a = (name.clone(), a.1, r, a.3.min(c), a.4.max(c)),
                None => out.push((name.clone(), r, r, c, c)),
            }
        }
    }
    out
}
fn grid_line(s: &mut S) -> Option<GridLine> {
    if s.word("auto") {
        return Some(GridLine::Auto);
    }
    if s.word("span") {
        return integer(s).filter(|n| (1..=10000).contains(n)).map(|n| GridLine::Span(n as u16));
    }
    if let Some(n) = integer(s) {
        return (n != 0 && n.abs() <= 10000).then_some(GridLine::Line(n as i16));
    }
    s.ident().map(|n| GridLine::Name(n.clone()))
}
fn grid_lines(s: &mut S) -> Option<(GridLine, GridLine)> {
    let a = grid_line(s)?;
    let b = if s.eat(&Tok::Delim('/')) { grid_line(s)? } else { implied(&a) };
    Some((a, b))
}
fn implied(a: &GridLine) -> GridLine {
    if let GridLine::Name(_) = a { a.clone() } else { GridLine::Auto }
}

// ---------------------------------------------------------------- сокращения

use Prop as P;
const SIDES_MARGIN: &[Prop] = &[P::MarginTop, P::MarginRight, P::MarginBottom, P::MarginLeft];
const SIDES_PADDING: &[Prop] = &[P::PaddingTop, P::PaddingRight, P::PaddingBottom, P::PaddingLeft];
const SIDES_INSET: &[Prop] = &[P::Top, P::Right, P::Bottom, P::Left];
const SIDES_BW: &[Prop] = &[P::BorderTopWidth, P::BorderRightWidth, P::BorderBottomWidth, P::BorderLeftWidth];
const SIDES_BS: &[Prop] = &[P::BorderTopStyle, P::BorderRightStyle, P::BorderBottomStyle, P::BorderLeftStyle];
const SIDES_BC: &[Prop] = &[P::BorderTopColor, P::BorderRightColor, P::BorderBottomColor, P::BorderLeftColor];
const BORDER: &[Prop] = &[
    P::BorderTopWidth, P::BorderRightWidth, P::BorderBottomWidth, P::BorderLeftWidth, P::BorderTopStyle,
    P::BorderRightStyle, P::BorderBottomStyle, P::BorderLeftStyle, P::BorderTopColor, P::BorderRightColor,
    P::BorderBottomColor, P::BorderLeftColor,
];
const FONT: &[Prop] = &[P::FontStyle, P::FontWeight, P::FontSize, P::LineHeight, P::FontFamily];
const BACKGROUND: &[Prop] =
    &[P::BackgroundColor, P::BackgroundImage, P::BackgroundPosition, P::BackgroundSize, P::BackgroundRepeat];
const TRANSITION: &[Prop] = &[P::TransitionProperty, P::TransitionDuration, P::TransitionTiming, P::TransitionDelay];
const ANIMATION: &[Prop] = &[
    P::AnimationName, P::AnimationDuration, P::AnimationTiming, P::AnimationDelay, P::AnimationCount,
    P::AnimationDirection, P::AnimationFill, P::AnimationPlay,
];

/// Полные свойства сокращения.
pub fn longhands(name: &str) -> Option<&'static [Prop]> {
    Some(match name {
        "margin" => SIDES_MARGIN,
        "padding" => SIDES_PADDING,
        "inset" => SIDES_INSET,
        "border-width" => SIDES_BW,
        "border-style" => SIDES_BS,
        "border-color" => SIDES_BC,
        "border" => BORDER,
        "border-top" => &[P::BorderTopWidth, P::BorderTopStyle, P::BorderTopColor],
        "border-right" => &[P::BorderRightWidth, P::BorderRightStyle, P::BorderRightColor],
        "border-bottom" => &[P::BorderBottomWidth, P::BorderBottomStyle, P::BorderBottomColor],
        "border-left" => &[P::BorderLeftWidth, P::BorderLeftStyle, P::BorderLeftColor],
        "border-radius" => &[P::RadiusTopLeft, P::RadiusTopRight, P::RadiusBottomRight, P::RadiusBottomLeft],
        "flex" => &[P::FlexGrow, P::FlexShrink, P::FlexBasis],
        "flex-flow" => &[P::FlexDirection, P::FlexWrap],
        "gap" => &[P::RowGap, P::ColumnGap],
        "overflow" => &[P::OverflowX, P::OverflowY],
        "font" => FONT,
        "background" => BACKGROUND,
        "transition" => TRANSITION,
        "animation" => ANIMATION,
        "outline" => &[P::OutlineWidth, P::OutlineStyle, P::OutlineColor],
        "text-decoration" => &[P::TextDecoration],
        "grid-area" => &[P::GridRowStart, P::GridColumnStart, P::GridRowEnd, P::GridColumnEnd],
        "grid-column" => &[P::GridColumnStart, P::GridColumnEnd],
        "grid-row" => &[P::GridRowStart, P::GridRowEnd],
        "place-items" => &[P::AlignItems, P::JustifyItems],
        "place-content" => &[P::AlignContent, P::JustifyContent],
        "place-self" => &[P::AlignSelf, P::JustifySelf],
        _ => return None,
    })
}

/// Слои фона: части между запятыми вне скобок.
pub fn layers(value: &[Tok]) -> Vec<&[Tok]> {
    let mut depth = 0;
    value
        .split(|t| {
            match t {
                Tok::Func(_) | Tok::Open(_) => depth += 1,
                Tok::Close(_) => depth -= 1,
                _ => {}
            }
            depth == 0 && *t == Tok::Comma
        })
        .collect()
}

/// Разбирает значение полного или сокращённого свойства.
pub fn parse_value(name: &str, value: &[Tok], base: &str) -> Option<Vec<Set>> {
    if name.starts_with("background") && name != "background-color" {
        let list = layers(value);
        if let [first, .., last] = list[..] {
            // Виден один слой, верхний. Цвет в CSS стоит только в нижнем.
            if list.iter().any(|l| l.is_empty()) {
                return None;
            }
            let mut out = parse_value(name, first, base)?;
            let color = |v: &[Set]| v.iter().position(|s| matches!(s, Set::BackgroundColor(_)));
            let low = parse_value(name, last, base)?;
            if let (Some(a), Some(b)) = (color(&out), color(&low)) {
                if !matches!(&out[a], Set::BackgroundColor(Color::Rgba(c)) if c.a == 0.0) {
                    return None;
                }
                out[a] = low[b].clone();
            }
            return Some(out);
        }
    }
    let mut s = S::new(value, base);
    let s = &mut s;
    if let Some(p) = Prop::find(name) {
        let v = p.parse(s)?;
        return s.done().then(|| vec![v]);
    }
    let init = |p: Prop| INITIAL.get_or_init(Style::initial).get(p);
    let props = longhands(name)?;
    let out = match name {
        "margin" | "padding" | "inset" | "border-width" | "border-style" | "border-color" => {
            let mut v = Vec::new();
            while !s.done() {
                // Значения одного типа: разбираем первым свойством и переносим.
                let at = s.t;
                v.push(at);
                props[0].parse(s)?;
            }
            let v = four(v)?;
            props.iter().zip(v).map(|(p, t)| p.parse(&mut S::new(t, base))).collect::<Option<Vec<_>>>()?
        }
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" | "outline" => {
            let side = name.strip_prefix("border-").unwrap_or("top");
            let triple: [Prop; 3] = if name == "outline" {
                [P::OutlineWidth, P::OutlineStyle, P::OutlineColor]
            } else {
                let l = longhands(&format!("border-{side}"))?;
                [l[0], l[1], l[2]]
            };
            let mut got = [None, None, None];
            while !s.done() {
                let i = (0..3).find(|i| {
                    got[*i].is_none() && {
                        got[*i] = s.try_(|s| triple[*i].parse(s));
                        got[*i].is_some()
                    }
                });
                i?;
            }
            let v: Vec<Set> = triple.iter().zip(got).map(|(p, g)| g.unwrap_or_else(|| init(*p))).collect();
            if name == "border" {
                let mut out = Vec::new();
                for (i, group) in [SIDES_BW, SIDES_BS, SIDES_BC].into_iter().enumerate() {
                    out.extend(group.iter().map(|p| retarget(&v[i], *p)));
                }
                out
            } else {
                v
            }
        }
        "border-radius" => {
            let read = |s: &mut S| {
                let mut v = Vec::new();
                while let Some(l) = Len::parse_positive(s) {
                    v.push(l);
                }
                four(v)
            };
            let x = read(s)?;
            let y = if s.eat(&Tok::Delim('/')) { read(s)? } else { x.clone() };
            let c = |i: usize| (x[i].clone(), y[i].clone());
            vec![Set::RadiusTopLeft(c(0)), Set::RadiusTopRight(c(1)), Set::RadiusBottomRight(c(2)), Set::RadiusBottomLeft(c(3))]
        }
        "flex" => {
            let (mut grow, mut shrink, mut basis) = (None, None, None);
            if s.word("none") {
                (grow, shrink, basis) = (Some(0.0), Some(0.0), Some(Len::Auto));
            }
            while !s.done() {
                if grow.is_none() {
                    if let Some(n) = positive(s) {
                        grow = Some(n);
                        shrink = positive(s);
                        continue;
                    }
                }
                if basis.is_some() {
                    return None;
                }
                basis = Some(flex_basis(s)?);
            }
            // С одним числом основа 0, с одной основой рост 1.
            let basis = basis.unwrap_or(Len::pct(0.0));
            vec![Set::FlexGrow(grow.unwrap_or(1.0)), Set::FlexShrink(shrink.unwrap_or(1.0)), Set::FlexBasis(basis)]
        }
        "flex-flow" => {
            let (mut d, mut w) = (None, None);
            while !s.done() {
                if d.is_none() {
                    d = FlexDirection::parse(s);
                    if d.is_some() {
                        continue;
                    }
                }
                if w.is_some() {
                    return None;
                }
                w = Some(FlexWrap::parse(s)?);
            }
            vec![Set::FlexDirection(d.unwrap_or(FlexDirection::Row)), Set::FlexWrap(w.unwrap_or(FlexWrap::NoWrap))]
        }
        "gap" | "overflow" | "place-items" | "place-content" | "place-self" => {
            let at = s.t;
            let first = props[0].parse(s)?;
            let second = if s.done() { props[1].parse(&mut S::new(at, base))? } else { props[1].parse(s)? };
            vec![first, second]
        }
        "font" => {
            let (mut style, mut weight_) = (None, None);
            loop {
                if s.word("normal") {
                    continue;
                }
                if style.is_none() {
                    style = s.try_(|s| FontStyle::parse(s).filter(|f| *f != FontStyle::Normal));
                    if style.is_some() {
                        continue;
                    }
                }
                if weight_.is_none() {
                    weight_ = s.try_(weight);
                    if weight_.is_some() {
                        continue;
                    }
                }
                break;
            }
            let fs = font_size(s)?;
            let lh = if s.eat(&Tok::Delim('/')) { line_height(s)? } else { LineHeight::Normal };
            vec![
                Set::FontStyle(style.unwrap_or(FontStyle::Normal)),
                Set::FontWeight(weight_.unwrap_or(Weight::Num(400))),
                Set::FontSize(fs),
                Set::LineHeight(lh),
                Set::FontFamily(families(s)?),
            ]
        }
        "background" => {
            let (mut color, mut image, mut pos, mut bsize, mut rep) = (None, None, None, None, None);
            if s.t.len() == 1 && s.word("none") {
                image = Some(Image::None);
            }
            while !s.done() {
                if image.is_none() {
                    image = s.try_(Image::parse);
                    if image.is_some() {
                        continue;
                    }
                }
                if color.is_none() {
                    color = Color::parse(s);
                    if color.is_some() {
                        continue;
                    }
                }
                if rep.is_none() {
                    rep = s.try_(repeat);
                    if rep.is_some() {
                        continue;
                    }
                }
                if pos.is_some() {
                    return None;
                }
                pos = Some(position(s)?);
                if s.eat(&Tok::Delim('/')) {
                    bsize = Some(BgSize::parse(s)?);
                }
            }
            let mut out: Vec<Set> = BACKGROUND.iter().map(|p| init(*p)).collect();
            if let Some(c) = color {
                out[0] = Set::BackgroundColor(c);
            }
            if let Some(i) = image {
                out[1] = Set::BackgroundImage(i.into());
            }
            if let Some(p) = pos {
                out[2] = Set::BackgroundPosition(p);
            }
            if let Some(b) = bsize {
                out[3] = Set::BackgroundSize(b);
            }
            if let Some(r) = rep {
                out[4] = Set::BackgroundRepeat(r);
            }
            out
        }
        "transition" => {
            let (mut p, mut d, mut t, mut l) = (vec![], vec![], vec![], vec![]);
            if !(s.t.len() == 1 && s.word("none")) {
                for mut part in s.commas() {
                    let (mut prop, mut dur, mut ease, mut delay) = (None, None, None, None);
                    while !part.done() {
                        if let Some(v) = time(&mut part) {
                            if dur.is_none() {
                                dur = Some(v).filter(|v| *v >= 0.0);
                                dur?;
                            } else if delay.is_none() {
                                delay = Some(v);
                            } else {
                                return None;
                            }
                        } else if let Some(e) = Some(()).filter(|_| ease.is_none()).and_then(|_| part.try_(Easing::parse)) {
                            ease = Some(e);
                        } else if prop.is_none() {
                            prop = Some(transited_one(&mut part)?);
                        } else {
                            return None;
                        }
                    }
                    for one in prop.unwrap_or(vec![Transited::All]) {
                        p.push(one);
                        d.push(dur.unwrap_or(0.0));
                        t.push(ease.clone().unwrap_or(Easing::EASE));
                        l.push(delay.unwrap_or(0.0));
                    }
                }
            } else {
                (d, t, l) = (vec![0.0], vec![Easing::EASE], vec![0.0]);
            }
            s.t = &[];
            vec![
                Set::TransitionProperty(p.into()),
                Set::TransitionDuration(d.into()),
                Set::TransitionTiming(t.into()),
                Set::TransitionDelay(l.into()),
            ]
        }
        "animation" => {
            let (mut names, mut d, mut t, mut l) = (vec![], vec![], vec![], vec![]);
            let (mut n, mut dir, mut fill, mut play) = (vec![], vec![], vec![], vec![]);
            for mut part in s.commas() {
                let (mut dur, mut delay, mut ease, mut cnt, mut di, mut fi, mut pl, mut name) =
                    (None, None, None, None, None, None, None, None);
                if part.done() {
                    return None;
                }
                while !part.done() {
                    // Каждое слово достаётся первому свободному месту, имя последним.
                    macro_rules! slot {
                        ($slot:ident, $f:expr) => {
                            if $slot.is_none() {
                                $slot = part.try_($f);
                                if $slot.is_some() {
                                    continue;
                                }
                            }
                        };
                    }
                    slot!(dur, time);
                    slot!(delay, time);
                    slot!(ease, Easing::parse);
                    slot!(cnt, count);
                    slot!(di, AnimDirection::parse);
                    slot!(fi, FillMode::parse);
                    slot!(pl, PlayState::parse);
                    slot!(name, animation_name);
                    return None;
                }
                if dur.is_some_and(|d| d < 0.0) {
                    return None;
                }
                names.push(name.unwrap_or_else(|| "".into()));
                d.push(dur.unwrap_or(0.0));
                l.push(delay.unwrap_or(0.0));
                t.push(ease.unwrap_or(Easing::EASE));
                n.push(cnt.unwrap_or(1.0));
                dir.push(di.unwrap_or(AnimDirection::Normal));
                fill.push(fi.unwrap_or(FillMode::None));
                play.push(pl.unwrap_or(PlayState::Running));
            }
            s.t = &[];
            if names.len() == 1 && names[0].is_empty() {
                names.clear();
            }
            vec![
                Set::AnimationName(names.into()),
                Set::AnimationDuration(d.into()),
                Set::AnimationTiming(t.into()),
                Set::AnimationDelay(l.into()),
                Set::AnimationCount(n.into()),
                Set::AnimationDirection(dir.into()),
                Set::AnimationFill(fill.into()),
                Set::AnimationPlay(play.into()),
            ]
        }
        "text-decoration" => {
            // Цвет, стиль и толщина принимаются, но линия всегда цвета текста.
            let d = decoration(s)?;
            while !s.done() {
                if Color::parse(s).is_none()
                    && !["solid", "double", "dotted", "dashed", "wavy"].iter().any(|w| s.word(w))
                    && Len::parse_length(s).is_none()
                {
                    return None;
                }
            }
            vec![Set::TextDecoration(d)]
        }
        "grid-area" => {
            let mut v = vec![grid_line(s)?];
            while s.eat(&Tok::Delim('/')) {
                v.push(grid_line(s)?);
            }
            if v.len() > 4 {
                return None;
            }
            // Порядок: начало строки, начало столбца, конец строки, конец столбца.
            let cs = v.get(1).cloned().unwrap_or_else(|| implied(&v[0]));
            let re = v.get(2).cloned().unwrap_or_else(|| implied(&v[0]));
            let ce = v.get(3).cloned().unwrap_or_else(|| implied(&cs));
            vec![Set::GridRowStart(v[0].clone()), Set::GridColumnStart(cs), Set::GridRowEnd(re), Set::GridColumnEnd(ce)]
        }
        "grid-column" => {
            let (a, b) = grid_lines(s)?;
            vec![Set::GridColumnStart(a), Set::GridColumnEnd(b)]
        }
        "grid-row" => {
            let (a, b) = grid_lines(s)?;
            vec![Set::GridRowStart(a), Set::GridRowEnd(b)]
        }
        _ => return None,
    };
    s.done().then_some(out)
}

/// То же значение для другой стороны рамки.
fn retarget(v: &Set, p: Prop) -> Set {
    match v {
        Set::BorderTopWidth(w) => match p {
            P::BorderRightWidth => Set::BorderRightWidth(w.clone()),
            P::BorderBottomWidth => Set::BorderBottomWidth(w.clone()),
            P::BorderLeftWidth => Set::BorderLeftWidth(w.clone()),
            _ => v.clone(),
        },
        Set::BorderTopStyle(w) => match p {
            P::BorderRightStyle => Set::BorderRightStyle(*w),
            P::BorderBottomStyle => Set::BorderBottomStyle(*w),
            P::BorderLeftStyle => Set::BorderLeftStyle(*w),
            _ => v.clone(),
        },
        Set::BorderTopColor(w) => match p {
            P::BorderRightColor => Set::BorderRightColor(*w),
            P::BorderBottomColor => Set::BorderBottomColor(*w),
            P::BorderLeftColor => Set::BorderLeftColor(*w),
            _ => v.clone(),
        },
        _ => v.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::tokenize;
    pub fn p(name: &str, value: &str) -> Option<Vec<Set>> {
        let t: Vec<Tok> = tokenize(value).into_iter().map(|t| t.tok).filter(|t| *t != Tok::Ws).collect();
        parse_value(name, &t, "")
    }
    #[test]
    fn shorthands() {
        assert_eq!(p("margin", "1px 2px 3px").unwrap()[3], Set::MarginLeft(Len::px(2.0)));
        assert_eq!(p("flex", "1").unwrap(), [Set::FlexGrow(1.0), Set::FlexShrink(1.0), Set::FlexBasis(Len::pct(0.0))]);
        assert_eq!(p("flex", "auto").unwrap()[0], Set::FlexGrow(1.0));
        assert_eq!(p("border", "2px solid red").unwrap().len(), 12);
        assert_eq!(p("border-left", "solid").unwrap()[0], Set::BorderLeftWidth(Len::px(3.0)));
        assert!(p("border", "2px 3px").is_none());
        assert_eq!(p("font", "italic bold 12px/1.5 A B, \"C\"").unwrap()[4], Set::FontFamily(vec!["A B".into(), "C".into()].into()));
        assert_eq!(p("background", "url(a.png) center / cover no-repeat #fff").unwrap()[3], Set::BackgroundSize(BgSize::Cover));
        assert_eq!(p("overflow", "auto").unwrap()[1], Set::OverflowY(Overflow::Auto));
        assert_eq!(p("inset", "0").unwrap().len(), 4);
        assert!(p("padding", "-1px").is_none());
        let a = p("animation", "spin 1s linear infinite, x 2s 1s both").unwrap();
        assert_eq!(a[0], Set::AnimationName(vec!["spin".into(), "x".into()].into()));
        assert_eq!(a[4], Set::AnimationCount(vec![f32::INFINITY, 1.0].into()));
        let t = p("transition", "width 0.2s ease-in, border-width 1s").unwrap();
        let Set::TransitionProperty(l) = &t[0] else { panic!() };
        assert_eq!(l.len(), 5);
    }
    #[test]
    fn grids() {
        assert!(p("grid-template-columns", "repeat(auto-fill, minmax(100px, 1fr)) 2fr").is_some());
        assert!(p("grid-template-columns", "minmax(1fr, 2px)").is_none());
        assert_eq!(p("grid-area", "a").unwrap()[1], Set::GridColumnStart(GridLine::Name("a".into())));
        assert!(p("grid-template-areas", "\"a a\" \"b a\"").is_none());
        assert!(p("grid-template-areas", "\"a a\" \"b .\"").is_some());
    }
}

//! Своя клавиатура поверх терминала: размер терминала она не меняет. Над окном программы она тоже лежит,
//! пока прозрачная, а обычной окно уступает место снизу, как клавиатуре Android.
//! Касания берёт раньше GPUI (`platform_wrap`), иначе быстрый набор двумя пальцами стал бы щипком.
//!
//! Раскладки, размеры, цвета, варианты по долгому нажатию, движение курсора по пробелу и порядок пальцев
//! взяты из HeliBoard (https://github.com/HeliBorg/HeliBoard, GPL-3.0) и написаны заново. Своя тут полоска
//! над буквами: вместо подсказок слов в ней Esc, Ctrl и стрелки. Её последняя кнопка открывает на месте букв
//! сетка макросов или калькулятор (`softpanel`), касания там разбирает уже GPUI. На вкладках «Текст» и
//! «Перевод» буквы остаются, но набранное уходит в строку панельки (`talk`).
use crate::{
    icons::{icon_control, icon_shift, Control},
    jni_bridge::haptic,
    keymap::{encode_named_key, ModState},
    layouts::{self, Layout},
    draft_field::{DraftCommand, COPY, CUT, PASTE, SELECT_ALL},
    keymap::KeyOutput,
    lock, talk,
    wayland::{self, Command, Press, Stroke, WindowId},
    Core, Route, Shared,
};
use gpui::{prelude::FluentBuilder as _, *};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

/// Долгое нажатие открывает варианты, у стирания и стрелок начинает повтор.
const HOLD: Duration = Duration::from_millis(300);
const REPEAT: Duration = Duration::from_millis(45);
/// Столько точек по пробелу — один шаг курсора.
const STEP: f32 = 10.0;
const OPTION: f32 = 38.0;
const BUBBLE: f32 = 46.0;
/// Вариантов в ряду, остальные встают вторым рядом.
const COLUMNS: usize = 8;

/// Высота полоски и ряда. `low` — телефон лежит боком.
pub const fn sizes(low: bool) -> (f32, f32) {
    if low { (30.0, 36.0) } else { (40.0, 51.4) }
}
pub const fn height(low: bool) -> f32 {
    sizes(low).0 + sizes(low).1 * 4.0
}
/// Верх и высота ряда. Пять рядов букв (тайский) встают в ту же высоту, что и четыре.
fn line(low: bool, count: usize, row: usize) -> (f32, f32) {
    let (strip, high) = sizes(low);
    let high = high * 4.0 / (count - 1) as f32;
    if row == 0 { (0.0, strip) } else { (strip + high * (row - 1) as f32, high) }
}

/// Вид прозрачных клавиш.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// Контуры светятся и переходят из голубого в фиолетовый.
    #[default]
    Neon,
    /// Тонкие контуры, терминал под ними гаснет книзу.
    #[serde(other)]
    Outline,
}

/// Цвета тем HeliBoard «Light» и «Dark», у прозрачных клавиш свои.
pub struct Skin {
    look: Option<Look>,
    dark: bool,
    pub back: Background,
    /// Облачко с вариантами, оно всегда непрозрачное.
    menu: Hsla,
    pub key: Hsla,
    pub side: Hsla,
    edge: Hsla,
    pub ink: Hsla,
    pub hint: Hsla,
    pub accent: Hsla,
}
impl Skin {
    pub fn new(dark: bool, look: Option<Look>) -> Self {
        let c = |v: u32| Hsla::from(rgb(v));
        let (back, key, side, ink, accent) = if dark {
            (c(0x263238), c(0x364248), c(0x2d393f), white(), c(0x5e97f6))
        } else {
            (c(0xe8eaed), white(), c(0xccced5), c(0x37474f), c(0x1a73e8))
        };
        let (edge, hint) = if dark { (0.25, 0.5) } else { (0.2, 0.7) };
        let skin = Self { look, dark, back: back.into(), menu: key, key, side, edge: black().opacity(edge), ink, hint: ink.opacity(hint), accent };
        let Some(look) = look else { return skin };
        let ink = if dark { white() } else { c(0x1f2a30) };
        // Затемнение, чтобы строки терминала не спорили с буквами.
        let (base, thin) = if dark { (c(0x07090e), 0.62) } else { (c(0xf4f6fa), 0.78) };
        let back = match look {
            Look::Neon => base.opacity(0.85).into(),
            Look::Outline => linear_gradient(180.0, linear_color_stop(base.opacity(thin), 0.0), linear_color_stop(base.opacity(0.94), 1.0)),
        };
        let menu = if dark { c(0x1b212b) } else { white() };
        Self { back, menu, key: ink.opacity(0.02), side: ink.opacity(0.08), edge: ink.opacity(0.26), ink, hint: ink.opacity(0.65), ..skin }
    }

    /// Цвет свечения на этом месте: 0 — левый край клавиатуры, 1 — правый.
    fn glow(&self, x: f32) -> Hsla {
        if self.look != Some(Look::Neon) {
            return self.accent;
        }
        let [a, b, c] = if self.dark { [0x2fd4ff, 0x5e97f6, 0xb983ff] } else { [0x0091c2, 0x1a73e8, 0x8a3ffc] };
        let (from, to, k) = if x < 0.5 { (a, b, x * 2.0) } else { (b, c, x * 2.0 - 1.0) };
        let (from, to) = (rgb(from), rgb(to));
        let mix = |a: f32, b: f32| a + (b - a) * k;
        Rgba { r: mix(from.r, to.r), g: mix(from.g, to.g), b: mix(from.b, to.b), a: 1.0 }.into()
    }

    /// Рамка и фон клавиши. `x` — её место по ширине, от 0 до 1.
    pub fn cap<E: Styled + ParentElement + gpui::prelude::FluentBuilder>(&self, body: E, x: f32, cap: Cap) -> E {
        let Cap { back, main, lit, down } = cap;
        let Some(look) = self.look else {
            return body.rounded(px(5.0)).bg(back).when(down, |d| d.bg(back.blend(self.ink.opacity(0.22)))).border_b_1().border_color(self.edge);
        };
        let (glow, neon) = (self.glow(x), look == Look::Neon);
        let fill = match () {
            _ if down => glow.opacity(0.5),
            _ if main && neon => glow.opacity(if self.dark { 0.55 } else { 0.9 }),
            _ if main => glow.opacity(0.22),
            _ if neon => glow.opacity(0.05),
            _ => back,
        };
        let line = match () {
            _ if lit => glow.blend(self.ink.opacity(0.35)),
            _ if neon => glow.opacity(0.75),
            _ if main => glow,
            _ => self.edge,
        };
        // Свечение — второй контур снаружи. Настоящая размытая тень дороже, она только у нажатой.
        let halo = (neon || lit || main).then(|| {
            div().absolute().top(px(-3.0)).bottom(px(-3.0)).left(px(-3.0)).right(px(-3.0)).rounded(px(10.5)).border_2().border_color(glow.opacity(if lit || !neon { 0.28 } else { 0.14 }))
        });
        body.rounded(px(8.5))
            .bg(fill)
            .border_1()
            .border_color(line)
            .children(halo)
            .when(down, |d| d.shadow(vec![BoxShadow { color: glow.opacity(0.6), offset: point(px(0.0), px(0.0)), blur_radius: px(10.0), spread_radius: px(0.0), inset: false }]))
    }
    /// Цвет знака на главной клавише, например на Enter.
    pub fn main_ink(&self) -> Hsla {
        if self.look == Some(Look::Outline) { self.accent.blend(self.ink.opacity(0.4)) } else { white() }
    }
}
/// Вид клавиши для [`Skin::cap`].
#[derive(Clone, Copy)]
pub struct Cap {
    /// Фон, когда клавиатура непрозрачная.
    pub back: Hsla,
    pub main: bool,
    pub lit: bool,
    pub down: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Key {
    /// Знак и что даст долгое нажатие первым: это же нарисовано в углу.
    Char(char, Option<char>),
    Space,
    Enter,
    Backspace,
    Named(&'static str, &'static str),
    /// Номер в `Core::last_tap`: Ctrl, Alt, Shift.
    Mod(usize),
    /// Буквы, две страницы символов и цифры.
    Page(usize),
    Lang,
    /// Другая половина полоски.
    More,
    /// Панель с макросами вместо букв и обратно.
    Tools,
    /// То, что делает остальное приложение.
    Ask(Ask),
    /// Пустое место: касание достаётся соседней клавише.
    Gap,
}
/// Вкладка панельки над буквами.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Tab {
    #[default]
    Macros,
    /// Клавиши из `extra-keys`.
    Keys,
    /// Черновик: набранное уходит в терминал целиком.
    Text,
    Translate,
    Calc,
}
impl Core {
    /// Открытая вкладка. `None` — панелька убрана.
    pub fn dock(&self) -> Option<Tab> {
        self.ui.keys_dock.then_some(self.dock_tab)
    }
    /// На месте букв сейчас другое: цифры калькулятора или сетка макросов.
    pub fn no_letters(&self) -> bool {
        match self.dock() {
            Some(Tab::Calc) => true,
            Some(Tab::Macros | Tab::Keys) => self.dock_full,
            _ => false,
        }
    }
    /// Набранное идёт не в терминал, а в строку этой вкладки.
    fn line(&self) -> Option<Tab> {
        self.dock().filter(|t| matches!(t, Tab::Text | Tab::Translate))
    }
    /// Меняет открытую строку. Выделение могло остаться от прежнего текста, поэтому сначала подгоняется.
    fn edit<T>(&mut self, f: impl FnOnce(&mut String, &mut talk::Sel, usize) -> T) -> T {
        let talks = self.dock_tab == Tab::Translate;
        let (line, sel, most) = if talks { (&mut self.talk.text, &mut self.talk.sel, crate::translate::MOST) } else { (&mut self.text_buf, &mut self.text_sel, usize::MAX) };
        *sel = (line.floor_char_boundary(sel.0), line.floor_char_boundary(sel.1));
        let was = talks.then(|| line.clone());
        let result = f(line, sel, most);
        if was.is_some_and(|w| w != self.talk.text) {
            self.talk.changed();
        }
        result
    }
    /// Меню правки над панелькой: есть ли выделенное и есть ли что выделять.
    pub fn edit_menu(&self) -> Option<(bool, bool)> {
        let (text, sel) = match self.line().filter(|_| self.text_menu)? {
            Tab::Translate => (&self.talk.text, self.talk.sel),
            _ => (&self.text_buf, self.text_sel),
        };
        Some((sel.0 != sel.1, !text.is_empty()))
    }
    /// Касания строки и пункты её меню.
    pub fn line_command(&mut self, command: DraftCommand) {
        if self.line().is_none() {
            return;
        }
        let was = self.text_menu;
        let mut paste = None;
        if command == DraftCommand::Menu(PASTE) {
            paste = Some(crate::android::get_clipboard());
        }
        self.text_menu = self.edit(|line, sel, most| match command {
            // Ещё одно касание по курсору открывает меню, как у полей Android.
            DraftCommand::Tap(at) => {
                let same = *sel == (at, at);
                *sel = (at, at);
                same && !was
            }
            DraftCommand::Caret(at) => {
                *sel = (at, at);
                false
            }
            DraftCommand::Select(from, to) => {
                *sel = (from, to);
                true
            }
            DraftCommand::Menu(SELECT_ALL) => {
                *sel = (0, line.len());
                !line.is_empty()
            }
            DraftCommand::Menu(item) => {
                let marked = sel.0.min(sel.1)..sel.0.max(sel.1);
                if matches!(item, CUT | COPY) && !marked.is_empty() {
                    crate::android::set_clipboard(&line[marked]);
                }
                match item {
                    CUT => _ = sel.0 != sel.1 && talk::put(line, sel, "\u{7f}", most),
                    COPY => sel.0 = sel.1,
                    _ => _ = talk::put(line, sel, &paste.unwrap_or_default(), most),
                }
                false
            }
        });
        self.repaint();
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    Hide,
    Glass,
    Menu,
    /// Клавиатура Android вместо этой.
    System,
    /// Показать или убрать панельку.
    Dock,
}
use Key::*;
type Row = Vec<(f32, Key)>;

const SYMBOLS: [[&str; 3]; 2] = [["1234567890", "@#$_&-+()/", "*\"':;!?"], ["~`|•√π÷×¶∆", "£¢€¥^°={}", "\\©®™℅[]"]];
/// Знаки в углах букв, по рядам.
const HINTS: [&str; 3] = ["1234567890", "@#$_&-+()/", "*\"':;!?"];
const DIGIT_HINTS: &str = "%\\|=[]<>{}";

/// Ещё варианты по долгому нажатию.
fn more(c: char) -> &'static str {
    match c {
        '1' => "¹½⅓¼⅛",
        '2' => "²⅔",
        '3' => "³¾⅜",
        '4' => "⁴",
        '5' => "⁵⅝",
        '7' => "⅞",
        '0' => "ⁿ∅",
        'е' => "ё",
        'ь' => "ъы",
        'х' => "ъ[{",
        'э' => "]}",
        'ы' => "і",
        'и' => "ї",
        'б' => "<",
        'ю' => ">",
        'a' => "àáâäæãåā",
        'e' => "éèêëē",
        'i' => "íîïīì",
        'o' => "óôöòœøōõ",
        'u' => "úûüùū",
        's' => "ß",
        'n' => "ñ",
        'c' => "ç",
        '.' => ",?!#)(/;'@:-\"+%&",
        '-' => "–—·",
        '+' => "±",
        '\'' => "’‚‘›‹",
        '"' => "”„“»«",
        '*' => "†‡★",
        '(' => "<{[",
        ')' => ">}]",
        '$' => "₽€£¥¢",
        '^' => "↑↓←→",
        '°' => "′″",
        '=' => "≠≈∞",
        '•' => "♪♥♠♦♣",
        '¶' => "§",
        '<' => "‹≤«",
        '>' => "›≥»",
        '!' => "¡",
        '?' => "¿",
        _ => "",
    }
}

const ESC: [(f32, Key); 8] = [
    (1.1, Named("ESC", "Esc")),
    (1.1, Named("TAB", "Tab")),
    (1.1, Mod(0)),
    (1.0, Mod(1)),
    (1.0, Named("LEFT", "←")),
    (1.0, Named("DOWN", "↓")),
    (1.0, Named("UP", "↑")),
    (1.0, Named("RIGHT", "→")),
];
const REST: [(f32, Key); 8] = [
    (1.2, Named("HOME", "Home")),
    (1.0, Named("END", "End")),
    (1.1, Named("PGUP", "PgUp")),
    (1.1, Named("PGDN", "PgDn")),
    (0.9, Named("DEL", "Del")),
    (0.9, Ask(Ask::Glass)),
    (0.9, Ask(Ask::Menu)),
    (0.9, Ask(Ask::Hide)),
];

fn rows(low: bool, page: usize, layout: &Layout, second: bool) -> Vec<Row> {
    let row = |before: &[(f32, Key)], keys: Row, after: &[(f32, Key)]| -> Row { [before, &keys, after].concat() };
    let strip = match (low, second) {
        // Боком на полоске помещается всё.
        (true, _) => row(&ESC, REST.to_vec(), &[(1.0, Tools)]),
        (false, false) => row(&[(1.0, More)], ESC.to_vec(), &[(1.0, Tools)]),
        (false, true) => row(&[(1.0, More)], REST.to_vec(), &[(1.0, Tools)]),
    };
    if page == 3 {
        let line = |left: (char, char), digits: &str, right: (f32, Key)| -> Row {
            let digits = digits.chars().map(|c| (2.4, Char(c, None))).collect();
            row(&[(1.4, Char(left.0, Some(left.1)))], digits, &[right])
        };
        return vec![
            strip,
            line(('+', '('), "123", (1.4, Char('%', Some('$')))),
            line(('-', ')'), "456", (1.4, Space)),
            line(('*', '/'), "789", (1.4, Backspace)),
            vec![
                (1.4, Page(0)),
                (1.0, Char(',', None)),
                (1.4, Page(1)),
                (2.4, Char('0', None)),
                (1.4, Char('=', Some('≠'))),
                (1.0, Char('.', Some(':'))),
                (1.4, Enter),
            ],
        ];
    }
    let set: Vec<Vec<char>> = if page == 0 { layout.rows.clone() } else { SYMBOLS[page - 1].map(|r| r.chars().collect()).into() };
    let last = set.len() - 1;
    let shift = page > 0 || layout.cased();
    // Все ряды одной ширины, у коротких остаток делится поровну по краям. Без Shift весь остаток у стирания.
    let all = set.iter().enumerate().map(|(i, r)| r.len() + if i < last { 0 } else { 1 + usize::from(shift) }).max().unwrap_or(1) as f32;
    let mut out = vec![strip];
    for (i, keys) in set.iter().enumerate() {
        // Знаки в углах идут от нижнего ряда: лишний ряд букв сверху остаётся без них.
        let hints = match page {
            0 => (i + 3).checked_sub(set.len()).map_or("", |i| HINTS[i]),
            1 if i == 0 => DIGIT_HINTS,
            _ => "",
        };
        let rest = all - keys.len() as f32;
        let line: Row = keys.iter().enumerate().map(|(n, c)| (1.0, Char(*c, hints.chars().nth(n)))).collect();
        out.push(if i < last {
            let gap = [(rest / 2.0, Gap)];
            let gap = if rest > 0.0 { &gap[..] } else { &[] };
            row(gap, line, gap)
        } else if shift {
            row(&[(rest / 2.0, [Mod(2), Page(2), Page(1)][page])], line, &[(rest / 2.0, Backspace)])
        } else {
            row(&[], line, &[(rest, Backspace)])
        });
    }
    let unit = all / 10.0;
    let dots = if page == 2 { ('<', '>') } else { (',', '.') };
    out.push(vec![
        (1.5 * unit, Page(usize::from(page == 0))),
        (unit, Char(dots.0, None)),
        (unit, if page == 0 { Lang } else { Page(3) }),
        (4.0 * unit, Space),
        (unit, Char(dots.1, None)),
        (1.5 * unit, Enter),
    ]);
    out
}

struct Touch {
    id: TouchId,
    key: Key,
    /// Место клавиши внутри клавиатуры.
    place: Bounds<Pixels>,
    /// Откуда считать движение по пробелу.
    from: Point<Pixels>,
    now: Point<Pixels>,
    since: Instant,
    /// Знак уже набран, или движение заменило нажатие.
    done: bool,
    /// С этим Shift, Ctrl или Alt уже что-то набрали, пока его держали.
    used: bool,
    /// Гаснет вместе с касанием, по нему останавливается повтор.
    on: Arc<AtomicBool>,
    /// Клавиша, которую держит окно программы.
    window: Option<(WindowId, u32)>,
}
impl Key {
    fn options(self, layout: &Layout) -> Vec<char> {
        let Char(c, first) = self else { return vec![] };
        let own = layout.more(c).map_or_else(|| more(c).chars().collect(), <[char]>::to_vec);
        first.into_iter().chain(own).collect()
    }
}
impl Touch {
    fn let_go(&self) {
        self.on.store(false, Ordering::Relaxed);
        if let Some((id, scan)) = self.window {
            wayland::send(Command::Press(id, Press { scan, ..Default::default() }));
        }
    }
    fn long(&self) -> bool {
        self.since.elapsed() >= HOLD
    }
    /// Открытые варианты: знаки, левый край и номер выбранного.
    fn options(&self, width: f32, layout: &Layout) -> Option<(Vec<char>, f32, usize)> {
        let list: Vec<char> = self.key.options(layout);
        if list.is_empty() || self.done || !self.long() {
            return None;
        }
        let columns = list.len().min(COLUMNS);
        let all = OPTION * columns as f32;
        let left = (self.place.center().x.as_f32() - OPTION / 2.0).min(width - all).max(0.0);
        let at = (((self.now.x.as_f32() - left) / OPTION).max(0.0) as usize).min(columns - 1);
        // Второй ряд вариантов выше первого.
        let up = self.now.y < self.place.origin.y - px(BUBBLE) && list.len() > COLUMNS;
        let at = (at + if up { COLUMNS } else { 0 }).min(list.len() - 1);
        Some((list, left, at))
    }
}

#[derive(Default)]
struct Board {
    shown: bool,
    /// Нажали то, что делает остальное приложение.
    asked: Option<Ask>,
    /// Вторая половина полоски.
    second: bool,
    low: bool,
    page: usize,
    /// Пусто, пока поверх клавиатуры что-то открыто.
    place: Option<(Bounds<Pixels>, Shared)>,
    layouts: Vec<Rc<Layout>>,
    /// Какой из языков сейчас.
    now: usize,
    held: Vec<Touch>,
}
thread_local!(static BOARD: RefCell<Board> = RefCell::default());

pub fn shown() -> bool {
    BOARD.with_borrow(|b| b.shown)
}
pub fn show(on: bool) {
    BOARD.with_borrow_mut(|b| {
        b.shown = on;
        if !on {
            b.release();
            // Иначе невидимые клавиши забирали бы касания у страницы, которая открылась вместо терминала.
            (b.page, b.place) = (0, None);
        }
    });
}
/// Открывает вкладку, `None` возвращает буквы и ввод в терминал.
pub fn open(core: &Shared, tab: Option<Tab>) {
    BOARD.with_borrow_mut(|b| b.page = 0);
    let mut c = lock(core);
    (c.dock_full, c.text_menu) = (false, false);
    c.ui.keys_dock |= tab.is_some();
    c.dock_tab = tab.unwrap_or(if c.dock_tab == Tab::Keys { Tab::Keys } else { Tab::Macros });
    if tab == Some(Tab::Translate) {
        let marked = c.sessions.active_mut().map(|s| s.selected_text()).unwrap_or_default();
        c.talk.open(&marked);
        // Выделенное уже в строке, меню копирования над терминалом больше ни к чему.
        if let Some(s) = c.sessions.active_mut() {
            s.selection = None;
        }
    }
}
/// Подпись клавиши, которая возвращает буквы.
pub fn letters() -> String {
    BOARD.with_borrow(|b| b.layout().alpha.clone())
}
/// Язык букв, которые сейчас на клавиатуре.
pub fn language() -> String {
    BOARD.with_borrow(|b| b.layout().code.clone())
}
/// Что попросили у приложения с прошлого кадра.
pub fn take_asked() -> Option<Ask> {
    BOARD.with_borrow_mut(|b| b.asked.take())
}
/// Где клавиатура лежит в этом кадре.
pub fn place(place: Option<(Bounds<Pixels>, Shared)>, low: bool) {
    BOARD.with_borrow_mut(|b| {
        if place.is_none() || b.low != low {
            b.release();
        }
        (b.place, b.low) = (place, low);
        if b.place.is_some() {
            b.refresh();
        }
    });
}

impl Board {
    fn release(&mut self) {
        self.held.drain(..).for_each(|t| t.let_go());
    }
    /// Перечитывает языки, когда их набор поменялся.
    fn refresh(&mut self) {
        if layouts::changed() || self.layouts.is_empty() {
            let code = self.layouts.get(self.now).map(|l| l.code.clone()).or_else(layouts::last);
            self.layouts = layouts::all();
            let code = code.unwrap_or_else(|| if crate::i18n::english() { "en" } else { "ru" }.into());
            self.now = self.layouts.iter().position(|l| l.code == code).unwrap_or(0);
        }
    }
    fn layout(&self) -> Rc<Layout> {
        self.layouts.get(self.now).cloned().unwrap_or_else(layouts::english)
    }
    fn rows(&self) -> Vec<Row> {
        rows(self.low, self.page, &self.layout(), self.second)
    }

    /// Набирает знак, если он ещё не набран. Вызывается, когда палец поднят или когда нажат следующий.
    fn finish(&mut self, i: usize, width: f32, core: &Shared) {
        let layout = self.layout();
        let t = &mut self.held[i];
        if t.done {
            return;
        }
        let option = t.options(width, &layout).map(|(list, _, at)| list[at]);
        t.done = true;
        let (key, long) = (t.key, t.long());
        match key {
            Char(plain, _) => {
                let mut c = lock(core);
                let shift = c.mods.shift.is_active();
                // В строке панельки Ctrl+A, C, X и V действуют на неё, если есть на что. Остальное идёт терминалу.
                if c.line().is_some() && c.mods.ctrl.is_active() {
                    let (marked, any) = c.edit(|line, sel, _| (sel.0 != sel.1, !line.is_empty()));
                    let item = match layout.latin(plain) {
                        'a' if any => Some(SELECT_ALL),
                        'c' if marked => Some(COPY),
                        'x' if marked => Some(CUT),
                        'v' => Some(PASTE),
                        _ => None,
                    };
                    if let Some(item) = item {
                        c.line_command(DraftCommand::Menu(item));
                        return self.commit(&mut c, "");
                    }
                }
                let ch = match option {
                    Some(ch) => ch,
                    None if c.mods.ctrl.is_active() || c.mods.alt.is_active() => layout.latin(plain),
                    None => plain,
                };
                self.commit(&mut c, &layout.say(ch, shift));
            }
            Space => {
                self.commit(&mut lock(core), " ");
                // После знака обычно снова буквы.
                if self.page != 3 {
                    self.page = 0;
                }
            }
            Lang if long => self.asked = Some(Ask::System),
            Lang => {
                (self.now, self.page) = ((self.now + 1) % self.layouts.len().max(1), 0);
                layouts::remember(&self.layout().code);
            }
            Ask(what) => self.asked = Some(what),
            More => self.second = !self.second,
            Tools => self.asked = Some(Ask::Dock),
            _ => {}
        }
        lock(core).repaint();
    }

    /// Shift и Ctrl действуют, пока их держат, а не на одну букву.
    fn commit(&mut self, c: &mut Core, text: &str) {
        say(c, text);
        for t in &mut self.held {
            if let Mod(i) = t.key {
                t.used = true;
                let state = modifier(c, i);
                if !state.is_active() {
                    *state = ModState::OneShot;
                }
            }
        }
    }
}

fn modifier(c: &mut Core, i: usize) -> &mut ModState {
    match i {
        0 => &mut c.mods.ctrl,
        1 => &mut c.mods.alt,
        _ => &mut c.mods.shift,
    }
}

/// Клавиша под пальцем и её место. Промежутков для касания нет: палец попадает в ближайшую.
fn at(rows: &[Row], low: bool, width: Pixels, pos: Point<Pixels>) -> (Key, Bounds<Pixels>) {
    let row = (1..rows.len()).rev().find(|r| pos.y.as_f32() >= line(low, rows.len(), *r).0).unwrap_or(0);
    let (top, high) = line(low, rows.len(), row);
    let one = width.as_f32() / rows[row].iter().map(|k| k.0).sum::<f32>();
    let (mut x, mut best) = (0.0, (f32::MAX, Gap, Bounds::default()));
    for &(weight, key) in &rows[row] {
        let wide = weight * one;
        let far = (x - pos.x.as_f32()).max(pos.x.as_f32() - x - wide).max(0.0);
        if key != Gap && far < best.0 {
            best = (far, key, Bounds::new(point(px(x), px(top)), gpui::size(px(wide), px(high))));
        }
        x += wide;
    }
    (best.1, best.2)
}

/// `true`, если касание принадлежит клавиатуре.
pub fn touch(ev: &TouchEvent) -> bool {
    BOARD.with_borrow_mut(|b| {
        let ours = b.held.iter().position(|t| t.id == ev.id);
        let Some((area, core)) = b.place.clone() else { return false };
        let width = area.size.width.as_f32();
        let pos = ev.position - area.origin;
        // На месте букв сетка или калькулятор, их касания разбирает GPUI.
        let panel = lock(&core).no_letters() && pos.y.as_f32() >= sizes(b.low).0;
        match (ev.phase, ours) {
            (TouchPhase::Started, None) if panel => false,
            // Отступ у края экрана тоже клавиатура: палец у самой кромки попадает в крайнюю букву.
            (TouchPhase::Started, _) if Bounds::new(area.origin - point(px(8.0), px(0.0)), area.size + size(px(16.0), px(0.0))).contains(&ev.position) => {
                // Второй палец завершает нажатие первого, иначе буквы встали бы не по порядку.
                (0..b.held.len()).for_each(|i| b.finish(i, width, &core));
                let (key, place) = at(&b.rows(), b.low, area.size.width, pos);
                let on = Arc::new(AtomicBool::new(true));
                b.held.push(Touch { id: ev.id, key, place, from: pos, now: pos, since: Instant::now(), done: false, used: false, on: on.clone(), window: None });
                haptic(0);
                if let Page(page) = key {
                    b.page = page;
                }
                let window = window_key(&lock(&core), key);
                if key == Enter && lock(&core).dock() == Some(Tab::Translate) {
                    talk::enter(&core, &b.layout().code);
                } else if let Some((id, scan)) = window {
                    // Окно само повторяет клавишу, пока её держат.
                    wayland::send(Command::Press(id, Press { scan, down: true, ..Default::default() }));
                    b.held.last_mut().unwrap().window = Some((id, scan));
                    return true;
                } else {
                    press(&core, key);
                }
                later(core, key, !key.options(&b.layout()).is_empty(), on);
                true
            }
            (TouchPhase::Started, _) | (_, None) => false,
            (TouchPhase::Moved, Some(i)) => {
                let (rows, low, layout) = (b.rows(), b.low, b.layout());
                let t = &mut b.held[i];
                t.now = pos;
                // Палец съехал на соседнюю букву: наберётся она.
                let near = Bounds::new(t.place.origin - point(px(8.0), px(8.0)), t.place.size + size(px(16.0), px(16.0)));
                if matches!(t.key, Char(..)) && !t.done && t.options(width, &layout).is_none() && !near.contains(&pos) {
                    if let (key @ Char(..), place) = at(&rows, low, area.size.width, pos) {
                        (t.key, t.place, t.since) = (key, place, Instant::now());
                        later(core.clone(), key, !key.options(&layout).is_empty(), t.on.clone());
                        lock(&core).repaint();
                    }
                }
                let steps = ((pos.x - t.from.x).as_f32() / STEP) as i32;
                if t.key == Space && steps != 0 {
                    t.done = true;
                    t.from.x += px(steps as f32 * STEP);
                    let name = if steps < 0 { "LEFT" } else { "RIGHT" };
                    (0..steps.abs()).for_each(|_| go(&mut lock(&core), name));
                } else if t.options(width, &layout).is_some() {
                    lock(&core).repaint();
                }
                true
            }
            (phase, Some(i)) => {
                if phase == TouchPhase::Ended {
                    b.finish(i, width, &core);
                }
                let t = b.held.swap_remove(i);
                t.let_go();
                let mut c = lock(&core);
                // Shift держали и печатали: после отпускания он выключается.
                if let (Mod(i), true) = (t.key, t.used) {
                    let state = modifier(&mut c, i);
                    if !state.is_locked() {
                        *state = ModState::Off;
                    }
                }
                c.repaint();
                true
            }
        }
    })
}
/// Повторяет стирание и стрелки, остальным перерисовывает экран, когда нажатие стало долгим.
fn later(core: Shared, key: Key, options: bool, on: Arc<AtomicBool>) {
    let repeats = matches!(key, Backspace | Named(..)) && !matches!(key, Named("ESC" | "TAB", _));
    if !repeats && !options {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(HOLD);
        while on.load(Ordering::Relaxed) {
            if !repeats {
                return lock(&core).repaint();
            }
            press(&core, key);
            std::thread::sleep(REPEAT);
        }
    });
}

/// Набранное: в строку панельки, когда она открыта, иначе в терминал.
fn say(c: &mut Core, text: &str) {
    if c.line().is_none() || c.mods.alt.is_active() || (c.mods.ctrl.is_active() && !text.is_empty()) {
        return c.commit_text(text);
    }
    type_in(c, text);
    for state in [&mut c.mods.shift, &mut c.mods.ctrl] {
        if *state == ModState::OneShot {
            *state = ModState::Off;
        }
    }
}
fn type_in(c: &mut Core, text: &str) {
    c.text_menu &= !c.edit(|line, sel, most| talk::put(line, sel, text, most));
}
fn go(c: &mut Core, name: &str) {
    let extend = c.mods.shift.is_active();
    if c.line().is_some() && c.edit(|line, sel, _| talk::walk(line, sel, name, extend)) {
        c.text_menu = false;
        return;
    }
    named(c, name);
}
fn named(c: &mut Core, name: &str) {
    let (app, mut mods) = (c.app_cursor(), c.mods);
    let out = encode_named_key(name, &mut mods, app);
    c.mods = mods;
    c.run_output(out);
}

/// Клавиша, которую можно держать в окне программы. С Ctrl, Alt и Shift она уходит обычным нажатием.
fn window_key(c: &Core, key: Key) -> Option<(WindowId, u32)> {
    let id = c.active_window().filter(|_| c.route == Route::Terminal && c.line().is_none())?;
    if [c.mods.ctrl, c.mods.alt, c.mods.shift].iter().any(|m| m.is_active()) {
        return None;
    }
    let bytes = match key {
        Enter => b"\r".to_vec(),
        Backspace => b"\x7f".to_vec(),
        Named(name, _) => match encode_named_key(name, &mut Default::default(), false) {
            KeyOutput::Bytes(b) => b,
            _ => return None,
        },
        _ => return None,
    };
    match wayland::decode(&bytes)[..] {
        [Stroke { key: wayland::Key::Code(scan), mods }] if mods == Default::default() => Some((id, scan)),
        _ => None,
    }
}

/// Клавиши, которые действуют сразу. Знаки ждут, пока палец поднимут.
fn press(core: &Shared, key: Key) {
    let mut c = lock(core);
    match key {
        Enter if c.line() == Some(Tab::Text) => c.submit_draft(),
        Enter => c.commit_text("\r"),
        Backspace => say(&mut c, "\u{7f}"),
        Named(name, _) => go(&mut c, name),
        Mod(i) => {
            let mut last = c.last_tap[i];
            modifier(&mut c, i).on_tap(crate::now_ms(), &mut last);
            c.last_tap[i] = last;
        }
        _ => {}
    }
    c.repaint();
}

/// Подпись клавиши.
fn label(key: Key, layout: &Layout, shift: bool) -> String {
    match key {
        Char(c, _) => layout.say(c, shift),
        Named(_, name) => name.into(),
        Mod(i) => ["Ctrl", "Alt", ""][i].into(),
        Page(page) => [&layout.alpha[..], "?123", "=\\<", "1234"][page].into(),
        Space => layout.name.clone(),
        _ => String::new(),
    }
}

/// `panel` встаёт на место букв.
pub fn render(core: &Shared, skin: &Skin, low: bool, panel: Option<AnyElement>) -> AnyElement {
    let (mods, dock) = {
        let c = lock(core);
        (c.mods, c.dock())
    };
    let glass = skin.look.is_some();
    BOARD.with_borrow(|b| {
        let layout = b.layout();
        let rows = b.rows();
        let count = rows.len();
        let shift = mods.shift.is_active();
        let high = line(low, count, 1).1;
        // Доли высоты клавиши: буква 55 %, слово 34 %, знак в углу 25 %.
        let face = high * 0.84;
        // `x` — место середины клавиши по ширине, от 0 до 1.
        let cap = |row: usize, weight: f32, key: Key, x: f32| {
            let cell = div().h_full().flex_basis(px(0.0)).flex_grow(weight).min_w(px(0.0));
            if key == Gap {
                return cell;
            }
            let strip = row == 0;
            let state = match key {
                Mod(0) => mods.ctrl,
                Mod(1) => mods.alt,
                Mod(_) => mods.shift,
                _ => ModState::Off,
            };
            let down = b.held.iter().any(|t| t.key == key);
            let ink = if state.is_active() || (key == Tools && dock.is_some()) { skin.accent.alpha(1.0) } else { skin.ink };
            let back = match key {
                Enter => skin.accent,
                Char(',' | '.' | '<' | '>' | '=', _) if row == count - 1 => skin.side,
                Char(..) | Space => skin.key,
                _ => skin.side,
            };
            let icon = if strip { 18.0 } else { face * 0.55 };
            let picture = match key {
                Enter => Some(icon_control(Control::Enter, icon, skin.main_ink()).into_any_element()),
                Backspace => Some(icon_control(Control::Backspace, icon, ink).into_any_element()),
                // На цифровом блоке пробел узкий, название языка туда не помещается.
                Space if b.page == 3 => Some(icon_control(Control::Space, icon, ink).into_any_element()),
                Lang => Some(icon_control(Control::Globe, icon, ink).into_any_element()),
                Mod(2) => Some(icon_shift(icon, ink, shift, state.is_locked()).into_any_element()),
                More => Some(icon_control(if b.second { Control::Back } else { Control::Next }, 16.0, ink).into_any_element()),
                Tools => Some(icon_control(Control::Grid, icon, ink).into_any_element()),
                Ask(Ask::Hide) => Some(icon_control(Control::Hide, icon, ink).into_any_element()),
                Ask(Ask::Menu) => Some(icon_control(Control::Menu, icon, ink).into_any_element()),
                Ask(Ask::Glass) => Some(icon_control(if glass { Control::Half } else { Control::Full }, icon, ink).into_any_element()),
                _ => None,
            };
            let text = if picture.is_some() { String::new() } else { label(key, &layout, shift) };
            let size = match key {
                Named(_, name) if name.chars().count() == 1 => 17.0,
                _ if strip => 12.5,
                Char(c, _) if b.page == 3 && c.is_ascii_digit() => face * 0.65,
                Char(..) => face * 0.55,
                // «1234» стоит на узкой клавише.
                Page(3) => face * 0.28,
                _ => face * 0.34,
            };
            let hint = if let Char(_, hint) = key { hint } else { None };
            let body = div()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(size))
                .text_color(if key == Space { skin.hint } else { ink })
                .whitespace_nowrap()
                // Стрелки в шрифте сидят ниже середины.
                .when(strip && size == 17.0, |d| d.pb(px(5.0)))
                .children(picture)
                .child(text);
            if strip {
                // На полоске клавиши без рамок, стрелка слева в кружке.
                let round = key == More;
                let body = if round { body.size(px(28.0)).rounded_full().bg(if glass { skin.ink.opacity(0.1) } else { skin.key }) } else { body.size_full().rounded(px(5.0)) };
                return cell.flex().items_center().justify_center().child(body.when(down, |d| d.bg(skin.ink.opacity(0.2))));
            }
            let sign = hint.map(|h| div().absolute().right(px(if glass { 4.0 } else { 2.5 })).top(px(if glass { 1.0 } else { 0.0 })).text_size(px(face * 0.25)).line_height(px(face * 0.32)).text_color(skin.hint).child(String::from(h)));
            let body = body.size_full().children(sign);
            let body = skin.cap(body, x, Cap { back, main: key == Enter, lit: down || state.is_active(), down });
            cell.px(px(2.4)).py(px(high * 0.08)).child(body)
        };
        let width = b.place.as_ref().map_or(0.0, |p| p.0.size.width.as_f32());
        // Нажатая буква видна над пальцем, при долгом нажатии там же варианты.
        let bubbles = b.held.iter().filter_map(|t| {
            let Char(c, _) = t.key else { return None };
            if t.done {
                return None;
            }
            let (list, left, chosen) = t.options(width, &layout).map_or_else(
                || (vec![c], (t.place.center().x.as_f32() - OPTION / 2.0).min(width - OPTION).max(0.0), None),
                |(list, left, at)| (list, left, Some(at)),
            );
            let lines = list.len().div_ceil(COLUMNS);
            let lines = (0..lines).rev().map(|line| {
                div().flex().children(list.iter().enumerate().skip(line * COLUMNS).take(COLUMNS).map(|(i, ch)| {
                    div()
                        .size(px(OPTION))
                        .h(px(BUBBLE - 2.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.0))
                        .when(chosen == Some(i), |d| d.bg(skin.accent.alpha(1.0)).text_color(white()))
                        .child(layout.say(*ch, shift))
                }))
            });
            Some(
                div()
                    .absolute()
                    .left(px(left))
                    .bottom(px(height(low)) - t.place.origin.y + px(2.0))
                    .flex()
                    .flex_col()
                    .rounded(px(5.0))
                    .bg(skin.menu.blend(skin.ink.opacity(0.08)))
                    .shadow_md()
                    .text_size(px(23.0))
                    .text_color(skin.ink)
                    .children(lines),
            )
        });
        let shown = if panel.is_some() { 1 } else { count };
        let rows = rows.into_iter().take(shown).enumerate().map(|(i, row)| {
            let high = if i == 0 { sizes(low).0 } else { high };
            let all: f32 = row.iter().map(|k| k.0).sum();
            let mut end = 0.0;
            div().w_full().h(px(high)).flex_shrink_0().flex().children(row.into_iter().map(|(w, k)| {
                end += w;
                cap(i, w, k, (end - w / 2.0) / all)
            }))
        });
        // Черта по верхнему краю отделяет прозрачную клавиатуру от терминала.
        let top = skin.look.map(|look| {
            let line = match look {
                Look::Neon => linear_gradient(90.0, linear_color_stop(skin.glow(0.0).opacity(0.7), 0.0), linear_color_stop(skin.glow(1.0).opacity(0.7), 1.0)),
                Look::Outline => skin.ink.opacity(0.16).into(),
            };
            div().absolute().top_0().left_0().right_0().h(px(1.0)).bg(line)
        });
        div()
            .relative()
            .w_full()
            .h(px(height(low)))
            .flex_shrink_0()
            .occlude()
            .flex()
            .flex_col()
            .children(rows)
            .children(panel)
            .children(top)
            .children(bubbles)
            .into_any_element()
    })
}

/// Признак «языки поменялись» общий на процесс, и соседний тест мог его забрать.
#[cfg(test)]
pub fn forget() {
    BOARD.with_borrow_mut(|b| b.layouts.clear());
}

/// Середина клавиши на экране, для проверок.
#[cfg(test)]
pub fn spot(name: &str) -> Point<Pixels> {
    BOARD.with_borrow(|b| {
        let area = b.place.as_ref().expect("клавиатура открыта").0;
        let rows = b.rows();
        for (i, row) in rows.iter().enumerate() {
            let one = area.size.width.as_f32() / row.iter().map(|k| k.0).sum::<f32>();
            let mut x = 0.0;
            for &(weight, key) in row {
                let found = match key {
                    Lang => name == "язык",
                    Enter => name == "ввод",
                    Backspace => name == "стереть",
                    Space => name == "пробел",
                    More => name == "ещё",
                    Tools => name == "панель",
                    Mod(2) => name == "shift",
                    Ask(Ask::Hide) => name == "спрятать",
                    Ask(Ask::Glass) => name == "стекло",
                    _ => label(key, &b.layout(), false) == name,
                };
                if found {
                    return area.origin + point(px((x + weight / 2.0) * one), px(line(b.low, rows.len(), i).0 + 8.0));
                }
                x += weight;
            }
        }
        panic!("нет клавиши {name}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn layouts_are_whole_and_touches_find_keys() {
        let (ru, en) = (layouts::russian(), layouts::english());
        for layout in [&ru, &en] {
            for page in 0..4 {
                // Полоска своя, у остальных рядов одна ширина.
                let wide: Vec<f32> = rows(false, page, layout, false)[1..].iter().map(|r| r.iter().map(|k| k.0).sum()).collect();
                assert!(wide.iter().all(|w| (w - wide[0]).abs() < 1e-3), "{page} {wide:?}");
            }
        }
        // Всё, что нужно в командной строке, есть и без долгого нажатия.
        let has = |c: char| (0..4).any(|p| rows(false, p, &en, false).iter().flatten().any(|k| matches!(k.1, Char(a, _) if a == c || en.upper(a) == c)));
        let lost: String = ('!'..='~').filter(|c| !has(*c)).collect();
        assert_eq!(lost, "");
        let key = |russian, x: f32, y: f32| at(&rows(false, 0, if russian { &ru } else { &en }, false), false, px(360.), point(px(x), px(y))).0;
        // Пустое место у края отдаёт касание букве.
        assert_eq!((key(false, 1., 120.), key(false, 359., 120.)), (Char('a', Some('@')), Char('l', Some(')'))));
        assert_eq!((key(true, 1., 60.), key(true, 359., 240.), key(true, 1., 170.), key(true, 60., 20.)), (Char('й', Some('1')), Enter, Mod(2), Named("ESC", "Esc")));
    }
}

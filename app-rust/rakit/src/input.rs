//! Указатель, пальцы, фокус, клавиши и ввод текста.
use crate::bind::On;
use crate::diag::{Diagnostic, Severity};
use crate::dom::{Dirty, ElementId, Id, State, NONE};
use crate::expr::Value;
use crate::form::{next_char, prev_char, word_at, Control, Range, THUMB};
use crate::layout::{BoxKind, NO_BOX, R};
use crate::nav::{pick, Dir};
use crate::paint::{bullet, can_select, debug_box, debug_line, glyph_bases, Item, Marked, Painter, Scene};
use crate::style::{Cursor, Display, Nav, Overflow, UserSelect, Visibility};
use crate::token::dir_of;
use crate::ui::{is_page, EventKind, Ui};
use std::collections::{BTreeMap, VecDeque};

/// Кнопка указателя.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Primary,
    Secondary,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    Enter,
    SelectLeft,
    SelectRight,
    SelectHome,
    SelectEnd,
    SelectAll,
}

/// Палец дальше этого от места нажатия прокручивает.
const SLOP: f32 = 10.0;
/// Скорость считается по последнему отрезку пути такой длины, в секундах.
const TRAIL: f64 = 0.06;
/// Палец, стоявший дольше, уже остановился: лететь нечему.
const STOPPED: f64 = 0.06;
/// Быстрее страница не летит, медленнее не начинает. Пикселей в секунду.
const FASTEST: f32 = 8000.0;
const SLOWEST: f32 = 50.0;
/// Торможение как у списков Android (`OverScroller`): с этой скоростью
/// полёт длится секунду, а `RATE` задаёт, как круто он затихает.
const SECOND: f32 = 0.015 * 9.80665 * 39.37 * 160.0 * 0.84 / 0.35;
const RATE: f32 = 2.358_2;
/// Второй взмах вдогонку в ту же сторону прибавляет скорость, если успел за это время.
const AGAIN: f64 = 0.4;

#[derive(Clone, Debug, Default)]
pub struct Pointer {
    x: f32,
    y: f32,
    inside: bool,
    hover: Option<ElementId>,
    used: bool,
    press_used: bool,
    buttons: u8,
    press: Option<ElementId>,
    click: Option<ElementId>,
    slide: Option<(ElementId, f64)>,
    select: Option<ElementId>,
    page: bool,
    touch: bool,
    start: (f32, f32),
    /// Палец прокручивает.
    pan: bool,
    /// Последние места пальца и когда он там был.
    trail: VecDeque<(f64, f32, f32)>,
    /// Скорость полёта, который остановило это касание, и когда.
    caught: Option<(f64, (f32, f32))>,
    /// Оси, по которым идёт прокрутка пальцем.
    axes: (f32, f32),
}

#[derive(Clone, Debug, Default)]
pub struct Focus {
    pub at: Option<ElementId>,
    /// Фокус пришёл не от указателя.
    pub visible: bool,
    accept: Option<ElementId>,
    accept_held: bool,
    accept_used: bool,
    show: bool,
    /// Направление, которое держат, и время до повтора.
    held: Option<(Dir, f32)>,
}

/// Выделение текста страницы: номера глифов в документе.
#[derive(Clone, Copy, Debug)]
pub struct PageSelection {
    pub root: Id,
    pub doc: u32,
    anchor: u32,
    focus: u32,
    count: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Fling {
    at: ElementId,
    /// Начальная скорость.
    v: (f32, f32),
    /// Сколько длится полёт и сколько уже прошло.
    whole: f32,
    past: f32,
}
impl Fling {
    fn new(at: ElementId, v: (f32, f32)) -> Option<Fling> {
        let speed = v.0.hypot(v.1);
        let k = (FASTEST / speed).min(1.0);
        let whole = (speed * k / SECOND).powf(1.0 / (RATE - 1.0));
        (speed >= SLOWEST).then_some(Fling { at, v: (v.0 * k, v.1 * k), whole, past: 0.0 })
    }
    fn left(&self) -> f32 {
        (1.0 - self.past / self.whole).max(0.0)
    }
    fn speed(&self) -> (f32, f32) {
        let k = self.left().powf(RATE - 1.0);
        (self.v.0 * k, self.v.1 * k)
    }
    /// Путь за `dt`. От частоты кадров он не зависит.
    fn step(&mut self, dt: f32) -> (f32, f32) {
        let from = self.left().powf(RATE);
        self.past += dt;
        let k = (from - self.left().powf(RATE)) * self.whole / RATE;
        (self.v.0 * k, self.v.1 * k)
    }
}

impl Pointer {
    fn mark(&mut self, now: f64) {
        if self.trail.len() >= 20 {
            self.trail.pop_front();
        }
        self.trail.push_back((now, self.x, self.y));
    }
    /// Скорость пальца, который отпустили в `now`: прямая по последним местам.
    fn speed(&self, now: f64) -> (f32, f32) {
        let Some(last) = self.trail.back().filter(|l| now - l.0 <= STOPPED) else { return (0.0, 0.0) };
        // Кадр мог затянуться, поэтому два последних места берутся всегда.
        let near = || self.trail.iter().rev().enumerate().take_while(|(i, p)| *i < 2 || last.0 - p.0 <= TRAIL).map(|(_, p)| (p.0 - last.0, (p.1 - last.1) as f64, (p.2 - last.2) as f64));
        let n = near().count() as f64;
        let (t, x, y) = near().fold((0.0, 0.0, 0.0), |a, p| (a.0 + p.0 / n, a.1 + p.1 / n, a.2 + p.2 / n));
        let (tt, tx, ty) = near().fold((0.0, 0.0, 0.0), |a, p| {
            let d = p.0 - t;
            (a.0 + d * d, a.1 + d * (p.1 - x), a.2 + d * (p.2 - y))
        });
        if tt < 1e-6 { (0.0, 0.0) } else { ((tx / tt) as f32, (ty / tt) as f32) }
    }
}

impl Ui {
    fn alive(&self, e: Option<ElementId>) -> Option<Id> {
        self.world.dom.resolve(e?)
    }
    fn control(&self, id: Id) -> Option<&Control> {
        self.world.dom.elem(id)?.control.as_ref()
    }
    fn is_text(&self, id: Id) -> bool {
        matches!(self.control(id), Some(Control::Text(_)))
    }
    fn disabled_inside(&self, id: Id) -> bool {
        self.world.dom.chain(id).any(|i| self.world.dom.elem(i).is_some_and(|e| e.disabled()))
    }
    pub fn focused(&self) -> Option<Id> {
        self.alive(self.focus.at)
    }
    /// Элемент с фокусом.
    pub fn focused_element(&self) -> Option<ElementId> {
        self.focused().map(|i| self.world.dom.handle(i))
    }
    fn scene(&self, doc: u32) -> Option<Scene> {
        Some(Scene::new(&self.slot(doc)?.layout, self.screen.ratio, None))
    }
    /// То же, но без того, что за краем экрана.
    fn scene_seen(&self, doc: u32) -> Option<Scene> {
        let screen = R { x: 0.0, y: 0.0, w: self.screen.width, h: self.screen.height };
        Some(Scene::new(&self.slot(doc)?.layout, self.screen.ratio, Some(screen).filter(|_| !self.paint_hidden)))
    }

    // ------------------------------------------------------------ состояния

    /// Раздаёт :hover, :active и :focus и помечает изменившиеся стили.
    fn sync_states(&mut self) {
        let dom = &self.world.dom;
        let mut want: BTreeMap<Id, State> = BTreeMap::new();
        for p in &self.pointers {
            if let Some(h) = self.alive(p.hover).filter(|_| !(p.touch && p.buttons == 0)) {
                dom.chain(h).for_each(|i| want.entry(i).or_default().hover = true);
            }
            if let Some(h) = self.alive(p.press).filter(|_| !p.pan) {
                dom.chain(h).for_each(|i| want.entry(i).or_default().active = true);
            }
        }
        if let Some(h) = self.alive(self.focus.accept) {
            dom.chain(h).for_each(|i| want.entry(i).or_default().active = true);
        }
        if let Some(f) = self.focused() {
            let s = want.entry(f).or_default();
            s.focus = true;
            // Текстовое поле показывает фокус и после касания.
            s.focus_visible = self.focus.visible || self.is_text(f);
            dom.chain(f).for_each(|i| want.entry(i).or_default().focus_within = true);
        }
        // Состояние есть только у тех, кому его дали в прошлый раз.
        let mut old: Vec<Id> = self.stated.iter().copied().chain(want.keys().copied()).collect();
        old.sort_unstable();
        old.dedup();
        old.retain(|i| (*i as usize) < dom.nodes.len() && dom.elem(*i).is_some_and(|e| e.state != want.get(i).copied().unwrap_or_default()));
        self.stated.clear();
        self.stated.extend(want.keys());
        for id in old {
            // Потомков состояние касается, только если об этом сказано в правилах.
            let reach = self.slot(self.world.dom.node(id).doc).map_or_else(Default::default, |d| d.rules.reach);
            let mut how = Dirty::Own;
            if let Some(e) = self.world.dom.elem_mut(id) {
                let new = want.get(&id).copied().unwrap_or_default();
                let was = std::mem::replace(&mut e.state, new);
                let focus = (was.focus, was.focus_visible, was.focus_within) != (new.focus, new.focus_visible, new.focus_within);
                if was.hover != new.hover && reach.hover || was.active != new.active && reach.active || focus && reach.focus {
                    how = Dirty::Deep;
                }
            }
            self.world.touch(id, how);
            self.dirty = true;
        }
    }

    /// После раскладки: фокус на видимом элементе, прокрутка к нему и новый
    /// элемент под указателем.
    pub(crate) fn settle_input(&mut self, placed: bool) {
        if let Some(f) = self.focused() {
            if !self.can_focus(f) {
                self.move_focus(None);
            } else if std::mem::take(&mut self.focus.show) {
                self.scroll_into_view(f);
            }
        }
        if let Some(f) = self.focused().filter(|f| self.is_text(*f)) {
            self.keep_caret(f);
        }
        if placed {
            // Номера глифов верны только для того же текста.
            if let Some(s) = self.selection {
                if self.slot(s.doc).is_none_or(|d| glyph_count(&d.layout) != s.count) {
                    self.clear_selection();
                }
            }
            for i in 0..self.pointers.len() {
                if self.pointers[i].inside && !self.pointers[i].pan {
                    self.find_hover(i);
                }
            }
        }
        self.sync_states();
    }

    // ------------------------------------------------------------ указатель

    /// Каким указателем управляют следующие вызовы: 0 это мышь, дальше пальцы.
    pub fn set_pointer(&mut self, n: usize, touch: bool) {
        let n = n.min(10);
        while self.pointers.len() <= n {
            self.pointers.push(Pointer::default());
        }
        self.pointer = n;
        self.pointers[n].touch = touch;
    }

    fn find_hover(&mut self, n: usize) {
        let (x, y) = (self.pointers[n].x, self.pointers[n].y);
        let hit = self.hit(x, y);
        let old = self.alive(self.pointers[n].hover);
        if let Some(h) = hit.filter(|h| !self.pointers[n].touch && old != Some(*h)) {
            // Звук наведения играет, когда указатель вошёл в его элемент.
            let dom = &self.world.dom;
            let owner = dom.chain(h).find(|i| dom.elem(*i).is_some_and(|e| e.style.sound_hover.is_some()));
            if let Some(o) = owner.filter(|o| !old.is_some_and(|p| dom.is_inside(p, *o)) && !self.disabled_inside(*o)) {
                self.sound(o, "", |s| &s.sound_hover);
            }
        }
        let p = &mut self.pointers[n];
        p.hover = hit.map(|h| self.world.dom.handle(h));
        p.used = hit.is_some_and(|h| self.world.dom.elem(h).is_some_and(|e| !is_page(&e.tag)));
    }
    /// Верхний элемент под точкой экрана.
    pub(crate) fn hit(&self, x: f32, y: f32) -> Option<Id> {
        let mut page = None;
        for i in self.order.iter().rev() {
            let Some(d) = self.slot(*i) else { continue };
            let Some(scene) = self.scene_seen(*i) else { continue };
            match scene.hit(&d.layout, &self.world.dom, x, y) {
                Some(h) if self.world.dom.elem(h).is_some_and(|e| !is_page(&e.tag)) => return Some(h),
                Some(h) => page = page.or(Some(h)),
                None => {
                    let on = x >= 0.0 && y >= 0.0 && x < self.screen.width && y < self.screen.height;
                    let shown = d.layout.of.get(d.root as usize).is_some_and(|b| *b != NO_BOX);
                    page = page.or((on && shown).then_some(d.root));
                }
            }
        }
        page
    }
    pub fn element_at(&self, x: f32, y: f32) -> Option<ElementId> {
        self.hit(x, y).map(|h| self.world.dom.handle(h))
    }
    fn pointer_used(&self) -> bool {
        let p = &self.pointers[self.pointer];
        p.used || (p.buttons != 0 && p.press_used)
    }

    /// `true`, если указатель над интерфейсом, а не над тем, что под ним.
    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        let (n, now) = (self.pointer, self.now);
        let p = &mut self.pointers[n];
        let (dx, dy) = ((x - p.x) * p.axes.0, (y - p.y) * p.axes.1);
        // Отпускание повторяет последнее место, скорость от него бы упала.
        let new = (x, y) != (p.x, p.y);
        (p.x, p.y, p.inside) = (x, y, true);
        if new && p.touch && p.buttons != 0 {
            p.mark(now);
        }
        if p.pan {
            if let Some(at) = self.alive(self.pointers[n].press) {
                self.scroll_chain(at, -dx, -dy);
            }
            return true;
        }
        if p.touch && p.buttons != 0 && p.slide.is_none() && !p.page {
            let far = (x - p.start.0, y - p.start.1);
            let len = far.0.hypot(far.1);
            let at = self.alive(self.pointers[n].press).filter(|_| len > SLOP);
            if let Some(id) = at.filter(|i| far.0.abs() > far.1.abs() && matches!(self.control(*i), Some(Control::Range { .. }))) {
                self.start_slide(id);
            } else if let Some(at) = at {
                let axes = match self.scrolls_both(at) {
                    true => (1.0, 1.0),
                    false if far.0.abs() > far.1.abs() => (1.0, 0.0),
                    false => (0.0, 1.0),
                };
                // Порог из пути вычитается, чтобы страница не прыгала.
                let k = 1.0 - SLOP / len;
                let step = (far.0 * k * axes.0, far.1 * k * axes.1);
                if self.scroll_chain(at, -step.0, -step.1) {
                    let p = &mut self.pointers[n];
                    (p.pan, p.axes) = (true, axes);
                    (p.click, p.select) = (None, None);
                    self.sync_states();
                    return true;
                }
            }
        }
        self.find_hover(n);
        self.sync_states();
        self.slide();
        if let Some(id) = self.alive(self.pointers[n].select).filter(|i| self.is_text(*i)) {
            self.place_caret(id, true);
        }
        self.drag_page();
        self.pointer_used()
    }

    /// Указатель ушёл с экрана.
    pub fn pointer_leave(&mut self) -> bool {
        let used = self.pointer_used();
        let p = &mut self.pointers[self.pointer];
        (p.inside, p.used, p.hover) = (false, false, None);
        self.sync_states();
        used
    }

    /// Система отобрала касание: ни щелчка, ни полёта.
    pub fn pointer_cancel(&mut self) {
        let p = &mut self.pointers[self.pointer];
        (p.pan, p.caught) = (false, None);
        (p.click, p.select, p.press) = (None, None, None);
        self.pointer_leave();
        self.pointer_button(Button::Primary, false);
    }

    /// `true`, если палец или мышь сейчас тянет ползунок, выделение или прокрутку.
    pub fn pointer_drags(&self) -> bool {
        let p = &self.pointers[self.pointer];
        p.slide.is_some() || p.page || p.pan || self.alive(p.select).is_some_and(|i| self.is_text(i))
    }

    /// Нажата ли у указателя хоть одна кнопка.
    pub fn pointer_held(&self, n: usize) -> bool {
        self.pointers.get(n).is_some_and(|p| p.buttons != 0)
    }

    pub fn pointer_button(&mut self, button: Button, pressed: bool) -> bool {
        self.pointer_clicks(button, pressed, 1)
    }

    /// Нажатие с номером щелчка подряд: 2 выделяет слово, 3 весь текст.
    pub fn pointer_clicks(&mut self, button: Button, pressed: bool, clicks: u32) -> bool {
        let bit = 1 << button as u8;
        let n = self.pointer;
        let held = self.pointers[n].buttons & bit != 0;
        if pressed && !held {
            self.focus.visible = false;
            self.focus.accept = None;
            // Касание летящей страницы только останавливает её.
            let flying = self.fling.take().filter(|_| self.pointers[n].touch);
            let caught = flying.is_some();
            let now = self.now;
            let hover = self.pointers[n].hover;
            if button == Button::Primary {
                let alone = self.pointers.iter().all(|p| p.buttons == 0);
                let p = &mut self.pointers[n];
                // Палец по полю не выделяет: каретка встанет, когда он отпущен.
                let select = hover.filter(|_| !p.touch);
                (p.click, p.select, p.start) = (hover, select, (p.x, p.y));
                p.caught = flying.map(|f| (now, f.speed()));
                p.trail.clear();
                p.mark(now);
                let at = self.alive(hover);
                if alone && !self.pointers[n].touch {
                    self.focus_on_press(at);
                }
                // Палец мог начать прокрутку: ползунок, каретку и выделение
                // он трогает, когда отпущен на месте.
                if !self.pointers[n].touch || clicks > 1 && !caught {
                    self.press_at(at, clicks);
                }
            } else {
                self.pointers[n].click = None;
            }
            let p = &mut self.pointers[n];
            if caught {
                (p.click, p.select) = (None, None);
            }
            p.press = hover;
            p.press_used = p.used;
            p.buttons |= bit;
            self.sync_states();
            if let Some(id) = self.alive(hover).filter(|i| button == Button::Primary && !self.disabled_inside(*i)) {
                self.sound(id, "", |s| &s.sound_press);
            }
            if button == Button::Secondary {
                if let Some(id) = self.alive(hover).filter(|i| !self.disabled_inside(*i)) {
                    self.emit(EventKind::ContextMenu, id, None, 0.0);
                }
            }
            return self.pointer_used();
        }
        if !pressed && held {
            let (used, now) = (self.pointer_used(), self.now);
            let p = &mut self.pointers[n];
            p.buttons &= !bit;
            let press = p.press.take();
            if button == Button::Primary {
                let (click, release) = (p.click.take(), p.hover);
                (p.select, p.page) = (None, false);
                let touch = p.touch;
                let still = (p.x - p.start.0).hypot(p.y - p.start.1) <= SLOP;
                let axes = std::mem::replace(&mut p.axes, (1.0, 1.0));
                let before = p.caught.take().filter(|c| now - c.0 < AGAIN);
                if std::mem::take(&mut p.pan) {
                    let v = p.speed(now);
                    let mut v = (-v.0 * axes.0, -v.1 * axes.1);
                    if let Some((_, b)) = before.filter(|(_, b)| v.0 * b.0 + v.1 * b.1 > 0.0 && v.0.hypot(v.1) >= SLOWEST) {
                        v = (v.0 + b.0 * axes.0, v.1 + b.1 * axes.1);
                    }
                    self.fling = press.and_then(|at| Fling::new(at, v));
                }
                self.end_slide();
                self.sync_states();
                if let (Some(a), Some(b)) = (self.alive(click), self.alive(release)) {
                    let here = still || self.world.dom.is_inside(b, a);
                    if touch && here && self.pointers.iter().all(|p| p.buttons == 0) {
                        // Палец ставит фокус, когда стало ясно, что это не прокрутка.
                        self.focus_on_press(Some(a));
                        self.press_at(Some(a), 1);
                        self.pointers[n].page = false;
                        self.end_slide();
                    }
                    self.click(a, b);
                }
                if touch {
                    let p = &mut self.pointers[n];
                    (p.hover, p.inside, p.used) = (None, false, false);
                }
            }
            self.sync_states();
            return used;
        }
        self.pointer_used()
    }

    /// Нажатие двигает ползунок, ставит каретку и начинает выделение.
    fn press_at(&mut self, at: Option<Id>, clicks: u32) {
        let n = self.pointer;
        if let Some(id) = at {
            self.start_slide(id);
        }
        if let Some(id) = at.filter(|i| self.is_text(*i)) {
            self.place_caret(id, false);
        }
        self.press_page(at, clicks, self.pointers[n].touch);
        if clicks > 1 {
            if let Some(id) = at {
                self.select_in_field(id, clicks);
            }
            self.pointers[n].select = None;
        }
    }

    /// Палец задержался на месте: выделяет слово под ним и открывает
    /// контекстное меню. Щелчка после этого не будет, а движение растит выделение.
    pub fn long_press(&mut self) -> bool {
        let n = self.pointer;
        let p = &self.pointers[n];
        if !p.touch || p.buttons == 0 || p.pan || p.slide.is_some() {
            return false;
        }
        let Some(id) = self.alive(p.press) else { return false };
        (self.pointers[n].click, self.pointers[n].select) = (None, None);
        if self.is_text(id) {
            self.focus_on_press(Some(id));
            self.place_caret(id, false);
            self.select_in_field(id, 2);
        } else {
            self.press_page(Some(id), 2, true);
            self.pointers[n].page = self.selection.is_some();
        }
        if !self.disabled_inside(id) {
            self.emit(EventKind::ContextMenu, id, None, 0.0);
        }
        self.sync_states();
        true
    }

    /// Стоит ли палец на текстовом поле.
    pub fn over_field(&self) -> bool {
        self.alive(self.pointers[self.pointer].press).is_some_and(|i| self.is_text(i))
    }

    /// Щелчок без движения указателя.
    pub fn tap(&mut self, x: f32, y: f32) -> bool {
        let Some(id) = self.hit(x, y).filter(|h| self.world.dom.elem(*h).is_some_and(|e| !is_page(&e.tag))) else { return false };
        self.click(id, id);
        true
    }

    /// Нажатие и отпускание встретились на общем предке.
    fn click(&mut self, press: Id, release: Id) {
        let dom = &self.world.dom;
        let Some(target) = dom.chain(press).find(|a| dom.is_inside(release, *a)) else { return };
        if !self.activate(target) {
            return;
        }
        // Щелчок по подписи достаётся её элементу формы.
        let Some(control) = self.labeled(target) else { return };
        if self.world.dom.is_inside(target, control) {
            return;
        }
        if self.can_focus(control) {
            self.move_focus(Some(control));
        }
        self.activate(control);
    }
    fn labeled(&self, id: Id) -> Option<Id> {
        let dom = &self.world.dom;
        let label = dom.chain(id).find(|i| dom.elem(*i).is_some_and(|e| &*e.tag == "label"))?;
        let form = |e: &crate::dom::Elem| matches!(&*e.tag, "button" | "input") && !matches!(e.control, Some(Control::Hidden));
        let mut found = None;
        let name = dom.elem(label)?.attr("for");
        let root = if name.is_some() { self.slot(dom.node(id).doc)?.root } else { label };
        dom.walk(root, &mut |i, e| {
            let fits = name.map_or(form(e), |n| e.id() == Some(n));
            if found.is_none() && fits {
                found = Some(i);
            }
        });
        found.filter(|i| dom.elem(*i).is_some_and(form))
    }
    fn activate(&mut self, id: Id) -> bool {
        if self.disabled_inside(id) {
            return false;
        }
        let mut toggled = false;
        if let Some(Control::Check { on, .. }) = self.control(id) {
            let on = !on;
            if self.write(id, on.into()) {
                if let Some(Control::Check { on: now, dirty }) = self.world.dom.elem_mut(id).and_then(|e| e.control.as_mut()) {
                    (*now, *dirty) = (on, true);
                }
                self.world.touch(id, Dirty::Deep);
                self.dirty = true;
                toggled = true;
            }
        }
        self.sound(id, "data-sound-click", |s| &s.sound_click);
        self.emit(EventKind::Click, id, None, 0.0);
        if toggled {
            self.input_event(id);
            self.emit(EventKind::Change, id, None, 0.0);
        }
        true
    }
    /// Звук события: `data-sound-*` или `-rk-sound-*` элемента либо ближайшего предка.
    fn sound(&mut self, id: Id, attr: &str, of: fn(&crate::style::Style) -> &crate::style::Sound) {
        let dom = &self.world.dom;
        let name = dom.chain(id).find_map(|i| {
            let e = dom.elem(i)?;
            e.attr(attr).filter(|_| !attr.is_empty()).map(Into::into).or_else(|| of(&e.style).clone())
        });
        self.sounds.extend(name);
    }

    /// Вид курсора мыши.
    pub fn cursor(&self) -> Cursor {
        let Some(id) = self.alive(self.pointers[0].hover) else { return Cursor::Auto };
        let Some(e) = self.world.dom.elem(id) else { return Cursor::Auto };
        match e.style.cursor {
            Cursor::Auto if self.is_text(id) => Cursor::Text,
            c => c,
        }
    }

    // ------------------------------------------------------------ ползунок

    fn start_slide(&mut self, id: Id) {
        if self.disabled_inside(id) {
            return;
        }
        if let Some(Control::Range { value, .. }) = self.control(id) {
            self.pointers[self.pointer].slide = Some((self.world.dom.handle(id), *value));
            self.slide();
        }
    }
    fn slide(&mut self) {
        let p = &self.pointers[self.pointer];
        let (x, y) = (p.x, p.y);
        let Some((at, _)) = p.slide else { return };
        let Some(id) = self.alive(Some(at)) else { return };
        if self.disabled_inside(id) {
            return self.end_slide();
        }
        let Some((lx, _)) = self.local(id, x, y) else { return };
        let (Some(r), Some(e)) = (self.rect_of(id), self.world.dom.elem(id)) else { return };
        let track = r.w - THUMB;
        let part = if track > 0.0 { ((lx - r.x - THUMB / 2.0) / track).clamp(0.0, 1.0) as f64 } else { 0.0 };
        let range = Range::of(e);
        self.set_range(id, range.fit(range.min * (1.0 - part) + range.max * part));
    }
    fn end_slide(&mut self) {
        let Some((at, was)) = self.pointers[self.pointer].slide.take() else { return };
        let Some(id) = self.alive(Some(at)) else { return };
        if matches!(self.control(id), Some(Control::Range { value, .. }) if *value != was) {
            self.emit(EventKind::Change, id, None, 0.0);
        }
    }
    fn set_range(&mut self, id: Id, v: f64) -> bool {
        if !matches!(self.control(id), Some(Control::Range { value, .. }) if *value != v) || !self.write(id, v.into()) {
            return false;
        }
        if let Some(Control::Range { value, dirty }) = self.world.dom.elem_mut(id).and_then(|e| e.control.as_mut()) {
            (*value, *dirty) = (v, true);
        }
        self.dirty = true;
        self.input_event(id);
        true
    }
    fn step_range(&mut self, id: Id, by: f64) {
        let (Some(Control::Range { value, .. }), Some(e)) = (self.control(id), self.world.dom.elem(id)) else { return };
        let v = Range::of(e).nudge(*value, by);
        if self.set_range(id, v) {
            self.emit(EventKind::Change, id, None, 0.0);
        }
    }

    fn input_event(&mut self, id: Id) {
        self.sound(id, "", |s| &s.sound_input);
        self.emit(EventKind::Input, id, None, 0.0);
    }

    /// Пишет значение элемента формы в модель. `false`, если нельзя.
    fn write(&mut self, id: Id, v: Value) -> bool {
        let Some(e) = self.world.dom.elem(id) else { return false };
        let (scope, Some((name, pos))) = (e.scope, e.binds.value.clone()) else { return true };
        match self.world.write_value(scope, &name, v) {
            Ok(_) => {
                self.models_changed();
                true
            }
            Err(why) => {
                let doc = self.world.dom.node(id).doc;
                let file = self.world.files.get(&doc).cloned().unwrap_or_else(|| "".into());
                let message = format!("the player cannot change '{name}': {why}");
                let d = Diagnostic { severity: Severity::Warning, file, pos, message };
                if !self.world.log.contains(&d) {
                    self.world.log.push(d);
                }
                false
            }
        }
    }

    /// Точка экрана в координатах элемента.
    fn local(&self, id: Id, x: f32, y: f32) -> Option<(f32, f32)> {
        let doc = self.world.dom.node(id).doc;
        let b = self.slot(doc)?.layout.box_of(id)?;
        self.scene(doc)?.local(b, x, y)
    }

    /// Рамка элемента на экране вместе с `transform` его самого и предков.
    pub fn bounds(&self, e: ElementId) -> Option<R> {
        let id = self.alive(Some(e))?;
        let doc = self.world.dom.node(id).doc;
        let l = &self.slot(doc)?.layout;
        Some(crate::layout::bounds(&self.scene(doc)?.matrix(l.box_of(id)?), &l.rect(id)?))
    }

    // ------------------------------------------------------------ прокрутка

    /// Колесо: крутит ближайшую область, которой есть куда двигаться.
    pub fn wheel(&mut self, dx: f32, dy: f32) -> bool {
        let p = &self.pointers[self.pointer];
        let from = if p.inside { self.alive(p.hover) } else { self.focused() };
        self.fling = None;
        let Some(from) = from else { return false };
        let done = self.scroll_chain(from, dx, dy);
        self.focus.show &= !done;
        done
    }
    /// Ближайшая область с прокруткой двигается в обе стороны.
    fn scrolls_both(&self, from: Id) -> bool {
        let Some(l) = self.slot(self.world.dom.node(from).doc).map(|d| &d.layout) else { return false };
        let mut b = l.box_of(from).unwrap_or(NO_BOX);
        while b != NO_BOX {
            let x = &l.boxes[b];
            if x.css.scrolls() && !matches!(x.kind, BoxKind::Control(..)) {
                let (p, size) = (l.padding_box(b), l.scroll_size(b));
                let can = |o: Overflow, room: f32| o != Overflow::Hidden && o != Overflow::Clip && room > 0.5;
                let (x, y) = (can(x.css.overflow_x, size.0 - p.w), can(x.css.overflow_y, size.1 - p.h));
                if x || y {
                    return x && y;
                }
            }
            b = x.anchor;
        }
        false
    }
    fn scroll_chain(&mut self, from: Id, dx: f32, dy: f32) -> bool {
        let doc = self.world.dom.node(from).doc;
        let Some(l) = self.slot(doc).map(|d| &d.layout) else { return false };
        let mut b = l.box_of(from).unwrap_or(NO_BOX);
        while b != NO_BOX {
            let x = &l.boxes[b];
            if let Some(e) = self.world.dom.elem(x.node).filter(|_| x.css.scrolls() && !matches!(x.kind, BoxKind::Control(..))) {
                let (p, size) = (l.padding_box(b), l.scroll_size(b));
                let room = ((size.0 - p.w).max(0.0), (size.1 - p.h).max(0.0));
                let moves = |o: Overflow, at: f32, d: f32, room: f32| o != Overflow::Hidden && o != Overflow::Clip && ((d > 0.0 && at < room) || (d < 0.0 && at > 0.0));
                let mx = moves(x.css.overflow_x, e.scroll.0, dx, room.0);
                let my = moves(x.css.overflow_y, e.scroll.1, dy, room.1);
                if mx || my {
                    let at = (
                        if mx { (e.scroll.0 + dx).clamp(0.0, room.0) } else { e.scroll.0 },
                        if my { (e.scroll.1 + dy).clamp(0.0, room.1) } else { e.scroll.1 },
                    );
                    let node = x.node;
                    self.scroll_to(node, at.0, at.1);
                    return true;
                }
            }
            b = x.anchor;
        }
        false
    }
    /// Когда случились следующие события указателя, в секундах от любого начала.
    /// Без этого время идёт только в `update`, и скорость пальца грубее.
    pub fn set_time(&mut self, now: f64) {
        self.now = now;
    }
    /// Движение по инерции. `true`, если что-то сдвинулось.
    pub(crate) fn advance_input(&mut self, dt: f32) -> bool {
        if dt <= 0.0 {
            return false;
        }
        self.now += dt as f64;
        if let Some((dir, wait)) = self.focus.held {
            if wait <= dt {
                self.focus.held = Some((dir, 0.12));
                self.navigate(dir);
            } else {
                self.focus.held = Some((dir, wait - dt));
            }
        }
        let Some(mut f) = self.fling.take() else { return false };
        let Some(at) = self.alive(Some(f.at)) else { return false };
        let step = f.step(dt);
        let moved = self.scroll_chain(at, step.0, step.1);
        if moved && f.past < f.whole {
            self.fling = Some(f);
        }
        moved
    }
    /// Страницу ведёт палец или инерция.
    pub fn moving_by_hand(&self) -> bool {
        self.input_running()
    }
    pub(crate) fn input_running(&self) -> bool {
        self.fling.is_some() || self.focus.held.is_some() || self.pointers.iter().any(|p| p.pan)
    }

    /// Прокручивает области вокруг элемента, чтобы он стал виден.
    pub fn show(&mut self, e: ElementId) {
        if let Some(id) = self.alive(Some(e)) {
            self.scroll_into_view(id);
        }
    }
    fn scroll_into_view(&mut self, id: Id) {
        let doc = self.world.dom.node(id).doc;
        let mut b = match self.slot(doc).and_then(|d| d.layout.box_of(id)) {
            Some(b) => b,
            None => return,
        };
        loop {
            let Some(l) = self.slot(doc).map(|d| &d.layout) else { return };
            b = if l.boxes[b].node == id && l.boxes[b].anchor != NO_BOX { l.boxes[b].anchor } else { b };
            let x = &l.boxes[b];
            let next = x.anchor;
            if x.node != NONE && x.node != id && x.css.scrolls() {
                let (Some(r), Some(e)) = (l.rect(id), self.world.dom.elem(x.node)) else { return };
                let p = l.padding_box(b);
                let least = |a: f32, z: f32, lo: f32, hi: f32| {
                    if a < lo {
                        a - lo
                    } else if z > hi {
                        (z - hi).min(a - lo)
                    } else {
                        0.0
                    }
                };
                let to = (e.scroll.0 + least(r.x, r.right(), p.x, p.right()), e.scroll.1 + least(r.y, r.bottom(), p.y, p.bottom()));
                if to != e.scroll {
                    let node = x.node;
                    self.scroll_to(node, to.0, to.1);
                }
            }
            if next == NO_BOX {
                return;
            }
            b = next;
        }
    }

    // ------------------------------------------------------------ фокус

    fn shown(&self, id: Id) -> bool {
        self.rect_of(id).is_some()
    }
    fn can_focus(&self, id: Id) -> bool {
        let Some(e) = self.world.dom.elem(id) else { return false };
        let form = matches!(&*e.tag, "button" | "input") && !matches!(e.control, Some(Control::Hidden));
        !e.disabled() && (form || tab_index(e.attr("tabindex")).is_some()) && self.shown(id) && e.style.visibility == Visibility::Visible
    }
    fn can_reach(&self, id: Id) -> bool {
        self.can_focus(id) && self.world.dom.elem(id).and_then(|e| tab_index(e.attr("tabindex"))).is_none_or(|t| t >= 0)
    }
    pub(crate) fn put_focus(&mut self, id: Option<Id>, visible: bool) {
        self.focus.at = id.map(|i| self.world.dom.handle(i));
        self.focus.visible = visible;
        self.sync_states();
    }
    fn move_focus(&mut self, to: Option<Id>) -> bool {
        let from = self.focused();
        if from == to {
            if to.is_none() {
                self.focus.at = None;
            }
            return false;
        }
        self.focus.accept = None;
        self.focus.at = to.map(|i| self.world.dom.handle(i));
        if let Some(f) = from {
            self.settle_text(f);
            self.emit(EventKind::Blur, f, None, 0.0);
        }
        if let Some(t) = to {
            if let Some(Control::Text(f)) = self.world.dom.elem_mut(t).and_then(|e| e.control.as_mut()) {
                f.settled = f.text.clone();
            }
            self.sound(t, "data-sound-focus", |s| &s.sound_focus);
            self.emit(EventKind::Focus, t, None, 0.0);
        }
        self.sync_states();
        true
    }
    /// `change` текстового поля, если с прошлого раза текст стал другим.
    fn settle_text(&mut self, id: Id) {
        if matches!(self.control(id), Some(Control::Text(f)) if f.half_number) {
            // Числа так и не набрали: возвращается то, что в модели.
            self.with_field(id, |f| f.half_number = false);
            if let Some(v) = self.bound(id) {
                let was = match self.control(id) {
                    Some(Control::Text(f)) => f.settled.clone(),
                    _ => String::new(),
                };
                self.world.set_control(id, &v);
                // Модель могла измениться раньше, чем текст стёрли.
                self.with_field(id, |f| f.settled = was);
            }
        }
        if let Some(Control::Text(f)) = self.world.dom.elem_mut(id).and_then(|e| e.control.as_mut()) {
            if f.settled != f.text {
                f.settled = f.text.clone();
                self.emit(EventKind::Change, id, None, 0.0);
            }
        }
    }
    pub fn set_focus(&mut self, e: Option<ElementId>) -> bool {
        let to = match e {
            None => None,
            Some(e) => match self.alive(Some(e)).filter(|i| self.can_focus(*i)) {
                Some(i) => Some(i),
                None => return false,
            },
        };
        self.focus.visible = true;
        self.move_focus(to);
        self.focus.show = true;
        self.dirty = true;
        self.sync_states();
        true
    }
    fn focus_on_press(&mut self, at: Option<Id>) {
        let to = at.and_then(|a| self.world.dom.chain(a).find(|i| self.can_focus(*i)));
        self.move_focus(to);
        self.sync_states();
    }
    fn by_key(&mut self) {
        self.focus.visible = true;
        self.sync_states();
    }

    /// Фокус в сторону стрелки; ползунок с фокусом меняет значение.
    pub fn navigate(&mut self, dir: Dir) -> bool {
        self.by_key();
        if let Some(id) = self.focused().filter(|i| matches!(self.control(*i), Some(Control::Range { .. }))) {
            if matches!(dir, Dir::Left | Dir::Right) {
                self.step_range(id, if dir == Dir::Right { 1.0 } else { -1.0 });
                return true;
            }
        }
        let to = match self.focused() {
            Some(f) => {
                let doc = self.world.dom.node(f).doc;
                self.nav_target(f, dir).or_else(|| self.pick_in(doc, self.rect_of(f), dir))
            }
            None => self.order.iter().rev().find_map(|d| self.pick_in(*d, None, dir)),
        };
        self.go_to(to)
    }
    /// Стрелка геймпада, которую держат: повтор через 0,4 с и дальше каждые 0,12 с.
    pub fn hold(&mut self, dir: Option<Dir>) {
        match dir {
            Some(d) if self.focus.held.map(|h| h.0) != Some(d) => {
                self.focus.held = Some((d, 0.4));
                self.navigate(d);
            }
            None => self.focus.held = None,
            _ => {}
        }
    }
    fn go_to(&mut self, to: Option<Id>) -> bool {
        let moved = to.is_some_and(|t| self.move_focus(Some(t)));
        if moved {
            self.focus.show = true;
            self.dirty = true;
        }
        moved
    }
    fn nav_target(&self, f: Id, dir: Dir) -> Option<Id> {
        let s = &self.world.dom.elem(f)?.style;
        let Nav::Id(name) = (match dir {
            Dir::Up => &s.nav_up,
            Dir::Down => &s.nav_down,
            Dir::Left => &s.nav_left,
            Dir::Right => &s.nav_right,
        }) else {
            return None;
        };
        let id = self.find(self.doc_id(self.world.dom.node(f).doc), name)?.index;
        self.can_focus(id).then_some(id)
    }
    fn focusable(&self, doc: u32) -> Vec<Id> {
        let mut out = Vec::new();
        if let Some(d) = self.slot(doc) {
            self.world.dom.walk(d.root, &mut |i, _| {
                if self.can_reach(i) {
                    out.push(i);
                }
            });
        }
        out
    }
    fn pick_in(&self, doc: u32, from: Option<R>, dir: Dir) -> Option<Id> {
        let l = &self.slot(doc)?.layout;
        let view = R { x: 0.0, y: 0.0, w: self.screen.width, h: self.screen.height };
        let list = self.focusable(doc).into_iter().filter(|i| self.world.dom.elem(*i).is_some_and(|e| !is_page(&e.tag)));
        let list = list.filter_map(|i| {
            let rect = l.rect(i)?;
            // Внешняя область прокрутки может показать элемент.
            let mut reach = rect;
            let mut b = l.box_of(i)?;
            while b != NO_BOX {
                if l.boxes[b].css.scrolls() && l.boxes[b].node != i {
                    reach = l.border_box(b);
                }
                b = l.boxes[b].anchor;
            }
            Some((i, rect, reach))
        });
        pick(&view, from.as_ref(), dir, list)
    }

    /// Следующий или прошлый элемент по порядку, как клавиша Tab.
    pub fn navigate_order(&mut self, forward: bool) -> bool {
        self.by_key();
        let to = match self.focused() {
            Some(f) => self.next_in_order(self.world.dom.node(f).doc, Some(f), forward),
            None => self.order.iter().rev().find_map(|d| self.next_in_order(*d, None, forward)),
        };
        self.go_to(to)
    }
    fn next_in_order(&self, doc: u32, from: Option<Id>, forward: bool) -> Option<Id> {
        let mut all = Vec::new();
        self.world.dom.walk(self.slot(doc)?.root, &mut |i, _| all.push(i));
        let tab = |i: Id| self.world.dom.elem(i).and_then(|e| tab_index(e.attr("tabindex")));
        let mut list: Vec<(i64, usize, Id)> = Vec::new();
        for (n, i) in all.iter().enumerate().filter(|a| self.can_reach(*a.1)) {
            list.push((tab(*i).filter(|t| *t > 0).unwrap_or(i64::MAX), n, *i));
        }
        let Some(from) = from else {
            list.sort();
            return if forward { list.first() } else { list.last() }.map(|l| l.2);
        };
        let at = all.iter().position(|i| *i == from)?;
        if tab(from).is_some_and(|t| t < 0) {
            // Вне порядка поиск идёт по документу.
            let near = if forward { list.iter().filter(|l| l.1 > at).min_by_key(|l| l.1) } else { list.iter().filter(|l| l.1 < at).max_by_key(|l| l.1) };
            if let Some(n) = near {
                return Some(n.2);
            }
        }
        list.sort();
        let key = (tab(from).filter(|t| *t > 0).unwrap_or(i64::MAX), at);
        let found = if forward { list.iter().find(|l| (l.0, l.1) > key).or(list.first()) } else { list.iter().rev().find(|l| (l.0, l.1) < key).or(list.last()) };
        found.map(|l| l.2)
    }

    /// Клавиша выбора: щелчок по элементу с фокусом при отпускании.
    pub fn accept(&mut self, pressed: bool) -> bool {
        self.by_key();
        if pressed {
            if !self.focus.accept_held {
                let at = self.focused();
                self.focus.accept_held = true;
                self.focus.accept_used = at.is_some();
                self.focus.accept = at.filter(|i| !self.is_text(*i)).map(|i| self.world.dom.handle(i));
                self.sync_states();
            }
            return self.focus.accept_used;
        }
        if !std::mem::take(&mut self.focus.accept_held) {
            return false;
        }
        let at = self.focus.accept.take();
        self.sync_states();
        if let Some(id) = self.alive(at) {
            self.click(id, id);
        }
        self.focus.accept_used
    }

    /// Кнопка «назад»: `data-on-back` от фокуса вверх или у верхнего документа.
    pub fn back(&mut self) -> bool {
        self.by_key();
        let from = self.focused().or_else(|| {
            let root = self.slot(*self.order.last()?)?.root;
            let kids = &self.world.dom.node(root).children;
            Some(kids.iter().copied().find(|c| self.world.dom.elem(*c).is_some_and(|e| &*e.tag == "body")).unwrap_or(root))
        });
        let Some(from) = from else { return false };
        let before = self.events.len();
        let chain: Vec<Id> = self.world.dom.chain(from).collect();
        let bound = chain.iter().any(|i| self.world.dom.elem(*i).is_some_and(|e| e.binds.on.iter().any(|h| h.on == On::Back)));
        self.sound(from, "", |s| &s.sound_back);
        self.emit(EventKind::Back, from, None, 0.0);
        bound || self.events.len() > before
    }

    // ------------------------------------------------------------ текст

    /// Меняет поле с фокусом; `false`, если модель не приняла текст.
    fn edit(&mut self, id: Id, f: impl FnOnce(&mut crate::form::Field) -> bool) -> bool {
        let Some(Control::Text(old)) = self.control(id).cloned() else { return false };
        let mut new = old.clone();
        if !f(&mut new) {
            return false;
        }
        let same = new.text == old.text;
        if !same {
            new.half_number = half_number(new.text.trim()) && matches!(self.bound(id), Some(Value::Num(_)));
        }
        if !same && !new.half_number && !self.write(id, new.text.as_str().into()) {
            return false;
        }
        if let Some(e) = self.world.dom.elem_mut(id) {
            e.control = Some(Control::Text(new));
        }
        self.world.touch(id, Dirty::Own);
        self.dirty = true;
        if !same {
            self.input_event(id);
        }
        true
    }
    /// Значение модели, с которым связан элемент формы.
    fn bound(&mut self, id: Id) -> Option<Value> {
        let e = self.world.dom.elem(id)?;
        let (scope, (name, pos)) = (e.scope, e.binds.value.clone()?);
        let doc = self.world.dom.node(id).doc;
        Some(self.world.eval(&crate::expr::Expr::Name(name.to_string()), scope, doc, pos))
    }
    fn with_field(&mut self, id: Id, f: impl FnOnce(&mut crate::form::Field)) {
        if let Some(Control::Text(x)) = self.world.dom.elem_mut(id).and_then(|e| e.control.as_mut()) {
            f(x);
            self.dirty = true;
        }
    }

    pub fn key(&mut self, key: Key) -> bool {
        self.by_key();
        let Some(id) = self.focused().filter(|i| self.is_text(*i)) else { return false };
        match key {
            Key::Backspace => {
                self.edit(id, |f| f.delete(false));
            }
            Key::Delete => {
                self.edit(id, |f| f.delete(true));
            }
            Key::Enter => self.settle_text(id),
            _ => self.with_field(id, |f| {
                let (low, high) = f.selection();
                let (before, after) = (prev_char(&f.text, f.caret), next_char(&f.text, f.caret));
                match key {
                    Key::Left => f.go(if low != high { low } else { before }, false),
                    Key::Right => f.go(if low != high { high } else { after }, false),
                    Key::Home => f.go(0, false),
                    Key::End => f.go(usize::MAX, false),
                    Key::SelectLeft => f.go(before, true),
                    Key::SelectRight => f.go(after, true),
                    Key::SelectHome => f.go(0, true),
                    Key::SelectEnd => f.go(usize::MAX, true),
                    _ => {
                        f.go(0, false);
                        f.go(usize::MAX, true);
                    }
                }
            }),
        }
        true
    }
    /// Набранный или вставленный текст.
    pub fn text_input(&mut self, text: &str) -> bool {
        self.by_key();
        let Some(id) = self.focused().filter(|i| self.is_text(*i)) else { return false };
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        self.edit(id, |f| f.insert(&clean));
        true
    }
    /// Меняет байты `from..to` поля с фокусом и ставит выделение: так правит текст клавиатура телефона.
    pub fn replace_text(&mut self, from: usize, to: usize, text: &str, anchor: usize, caret: usize) -> bool {
        let Some(id) = self.focused().filter(|i| self.is_text(*i)) else { return false };
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        let fit = |t: &str, mut i: usize| {
            i = i.min(t.len());
            while !t.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        self.edit(id, |f| {
            let (a, b) = (fit(&f.text, from), fit(&f.text, to.max(from)));
            (f.anchor, f.caret) = (a, b);
            f.insert(&clean)
        });
        self.with_field(id, |f| (f.anchor, f.caret) = (fit(&f.text, anchor), fit(&f.text, caret)));
        true
    }
    /// Текст поля с фокусом, другой конец выделения и каретка в байтах.
    pub fn focused_field(&self) -> Option<(&str, usize, usize)> {
        match self.control(self.focused()?)? {
            Control::Text(f) => Some((&f.text, f.anchor, f.caret)),
            _ => None,
        }
    }
    pub fn focused_password(&self) -> bool {
        self.focused().is_some_and(|i| matches!(self.control(i), Some(Control::Text(f)) if f.password))
    }
    /// Место каретки на экране.
    pub fn caret_rect(&mut self) -> Option<R> {
        let id = self.focused()?;
        let (x, _) = self.caret_x(id)?;
        let r = self.rect_of(id)?;
        let doc = self.world.dom.node(id).doc;
        let b = self.slot(doc)?.layout.box_of(id)?;
        let area = self.slot(doc)?.layout.content_box(b);
        Some(R { x: area.x + x, y: r.y, w: 1.0, h: r.h })
    }
    /// Каретка от начала содержимого поля и ширина этого содержимого.
    fn caret_x(&mut self, id: Id) -> Option<(f32, f32)> {
        let e = self.world.dom.elem(id)?;
        let Some(Control::Text(f)) = &e.control else { return None };
        let css = e.style.clone();
        let dot = bullet(&mut self.shaper, &css);
        let shown = f.shown(dot);
        let x = self.shaper.width(&css, &shown[..f.to_shown(f.caret, dot)]);
        let scroll = f.scroll;
        let d = self.slot(self.world.dom.node(id).doc)?;
        Some((x - scroll, d.layout.content_box(d.layout.box_of(id)?).w))
    }
    fn keep_caret(&mut self, id: Id) {
        let Some((x, w)) = self.caret_x(id) else { return };
        let by = if x < 0.0 { x } else { (x + 1.0 - w).max(0.0) };
        if by != 0.0 {
            self.with_field(id, |f| f.scroll = (f.scroll + by).max(0.0));
        }
    }
    fn place_caret(&mut self, id: Id, extend: bool) {
        if self.disabled_inside(id) {
            return;
        }
        let p = &self.pointers[self.pointer];
        let Some((x, _)) = self.local(id, p.x, p.y) else { return };
        let doc = self.world.dom.node(id).doc;
        let Some(area) = self.slot(doc).and_then(|d| Some(d.layout.content_box(d.layout.box_of(id)?))) else { return };
        let Some(e) = self.world.dom.elem(id) else { return };
        let Some(Control::Text(f)) = &e.control else { return };
        let css = e.style.clone();
        let dot = bullet(&mut self.shaper, &css);
        let shown = f.shown(dot);
        let x = x - area.x + f.scroll;
        // Строка меряется один раз, а точно только у ближайших границ.
        let gap = css.letter_spacing.or0(0.0);
        let runs = self.shaper.shape(&css, &shown);
        let mut glyphs = runs.iter().flat_map(|r| r.glyphs.iter().map(|g| (r.start + g.start as usize, g.advance))).peekable();
        let (mut marks, mut pen, mut from) = (vec![(0, 0.0f32)], 0.0f32, 0);
        let (mut i, mut end) = (0, 0);
        while i < f.text.len() {
            let next = next_char(&f.text, i);
            // У пароля вместо каждого знака точка.
            end += if f.password { f.text[i..next].chars().count() * dot.len_utf8() } else { next - i };
            i = next;
            while let Some((_, w)) = glyphs.next_if(|g| g.0 < end) {
                pen += w;
            }
            pen += gap * shown[from..end].chars().count() as f32;
            from = end;
            marks.push((i, pen));
        }
        let near = (0..marks.len()).min_by(|a, b| (marks[*a].1 - x).abs().total_cmp(&(marks[*b].1 - x).abs())).unwrap_or(0);
        let mut best = (0, f32::INFINITY);
        for (at, _) in &marks[near.saturating_sub(2)..(near + 3).min(marks.len())] {
            let d = (self.shaper.width(&css, &shown[..f.to_shown(*at, dot)]) - x).abs();
            if d < best.1 {
                best = (*at, d);
            }
        }
        self.with_field(id, |f| f.go(best.0, extend));
    }
    fn select_in_field(&mut self, id: Id, clicks: u32) {
        self.with_field(id, |f| {
            let (a, b) = if clicks == 2 { word_at(&f.text, f.caret) } else { (0, f.text.len()) };
            f.go(a, false);
            f.go(b, true);
        });
    }

    // ------------------------------------------------------------ выделение

    /// Глиф страницы под указателем: место между глифами и глиф под ним.
    fn glyph_at(&self, doc: u32) -> Option<(u32, u32, u32)> {
        let p = &self.pointers[self.pointer];
        let l = &self.slot(doc)?.layout;
        let scene = self.scene(doc)?;
        let bases = glyph_bases(l);
        let count = glyph_count(l);
        let mut best: Option<(f32, u32, u32)> = None;
        for (i, b) in l.boxes.iter().enumerate() {
            let BoxKind::Lines(f) = &b.kind else { continue };
            let Some((x, y)) = scene.local(i, p.x, p.y) else { continue };
            let (x, y) = (x - b.inner.0, y - b.inner.1);
            for part in &f.parts {
                let t = &f.texts[part.text as usize];
                if !can_select(&self.world.dom, t.node, &t.css) {
                    continue;
                }
                let away = (part.baseline - t.metrics.ascent - y).max(y - part.baseline - t.metrics.descent).max(0.0) * 10_000.0;
                for g in part.from..part.to {
                    let left = f.xs[(part.first + g - part.from) as usize];
                    let right = left + t.glyphs[g as usize].1.advance;
                    let d = away + (left - x).max(x - right).max(0.0);
                    if best.is_none_or(|b| d < b.0) {
                        let n = bases[&(i, part.text)] + g;
                        best = Some((d, if x > (left + right) / 2.0 { n + 1 } else { n }, n));
                    }
                }
            }
        }
        best.map(|b| (b.1, b.2, count))
    }
    fn press_page(&mut self, at: Option<Id>, clicks: u32, touch: bool) {
        self.dirty |= self.selection.take().is_some();
        self.pointers[self.pointer].page = false;
        let Some(id) = at else { return };
        let dom = &self.world.dom;
        let closed = dom.chain(id).filter_map(|i| dom.elem(i)).any(|e| matches!(&*e.tag, "button" | "input") || e.style.user_select == UserSelect::None);
        if closed || (touch && clicks < 2) {
            return;
        }
        let doc = dom.node(id).doc;
        let Some(root) = self.slot(doc).map(|d| d.root) else { return };
        let Some((edge, glyph, count)) = self.glyph_at(doc) else { return };
        let (mut anchor, mut focus) = (edge, edge);
        if clicks > 1 {
            if let Some((a, b)) = self.text_range(doc, glyph, clicks > 2) {
                (anchor, focus) = (a, b);
            }
        }
        self.selection = Some(PageSelection { root, doc, anchor, focus, count });
        self.pointers[self.pointer].page = clicks < 2;
        self.dirty = true;
    }
    /// Глифы слова или всего блока вокруг глифа.
    fn text_range(&self, doc: u32, glyph: u32, all: bool) -> Option<(u32, u32)> {
        let l = &self.slot(doc)?.layout;
        let bases = glyph_bases(l);
        for (i, b) in l.boxes.iter().enumerate() {
            let BoxKind::Lines(f) = &b.kind else { continue };
            for (k, t) in f.texts.iter().enumerate() {
                let base = bases[&(i, k as u32)];
                let len = t.glyphs.len() as u32;
                if !(base..base + len).contains(&glyph) {
                    continue;
                }
                if all {
                    let last = f.texts.len() as u32 - 1;
                    return Some((bases[&(i, 0)], bases[&(i, last)] + f.texts[last as usize].glyphs.len() as u32));
                }
                let (a, z) = word_at(&t.text, t.glyphs[(glyph - base) as usize].1.start as usize);
                let place = |at: usize| t.glyphs.iter().position(|g| g.1.start as usize >= at).map_or(len, |p| p as u32);
                return Some((base + place(a), base + place(z)));
            }
        }
        None
    }
    fn drag_page(&mut self) {
        if !self.pointers[self.pointer].page {
            return;
        }
        let Some(doc) = self.selection.map(|s| s.doc) else { return };
        let Some((edge, _, _)) = self.glyph_at(doc) else { return };
        if let Some(s) = self.selection.as_mut().filter(|s| s.focus != edge) {
            s.focus = edge;
            self.dirty = true;
        }
    }
    pub fn clear_selection(&mut self) {
        self.dirty |= self.selection.take().is_some();
    }
    /// Выделен ли текст; дешевле, чем собирать его целиком.
    pub fn has_selected_text(&self) -> bool {
        let field = self.focused().and_then(|i| self.control(i));
        if let Some(Control::Text(f)) = field.filter(|c| matches!(c, Control::Text(f) if f.caret != f.anchor)) {
            return !f.password;
        }
        self.selection.is_some_and(|s| s.anchor != s.focus) && !self.selected_text().is_empty()
    }
    /// Выделенный текст поля или страницы.
    pub fn selected_text(&self) -> String {
        if let Some(Control::Text(f)) = self.focused().and_then(|i| self.control(i)) {
            if !f.selected().is_empty() {
                // Пароль копировать нельзя.
                return if f.password { String::new() } else { f.selected().into() };
            }
        }
        let mut out = String::new();
        let Some(s) = self.selection else { return out };
        let Some(d) = self.slot(s.doc) else { return out };
        let (low, high) = (s.anchor.min(s.focus), s.anchor.max(s.focus));
        let bases = glyph_bases(&d.layout);
        for (i, b) in d.layout.boxes.iter().enumerate() {
            let BoxKind::Lines(f) = &b.kind else { continue };
            let mut first = true;
            for (k, t) in f.texts.iter().enumerate() {
                let base = bases[&(i, k as u32)];
                let len = t.glyphs.len() as u32;
                let (a, z) = (low.max(base), high.min(base + len));
                if a >= z || !can_select(&self.world.dom, t.node, &t.css) {
                    continue;
                }
                let at = |g: u32| if g < len { t.glyphs[g as usize].1.start as usize } else { t.text.len() };
                if first && !out.is_empty() {
                    out.push('\n');
                }
                first = false;
                out.push_str(&t.text[at(a - base)..at(z - base)]);
            }
        }
        out
    }

    // ------------------------------------------------------------ картинка

    /// Что рисовать сейчас, снизу вверх.
    pub fn paint(&mut self) -> Vec<Item> {
        let mut out = Vec::new();
        // Вторая попытка нужна картинкам, размер которых ещё не читали.
        for _ in 0..2 {
            out.clear();
            let mut missing = Vec::new();
            for i in self.order.clone() {
                let Some(scene) = self.scene_seen(i) else { continue };
                let focus = self.focused();
                let marked = self.selection.filter(|s| s.doc == i && s.anchor != s.focus);
                let marked = marked.map(|s| Marked { from: s.anchor.min(s.focus), to: s.anchor.max(s.focus) });
                let mut screen = R { x: 0.0, y: 0.0, w: self.screen.width, h: self.screen.height };
                if self.paint_hidden {
                    screen = R { x: -1.0e6, y: -1.0e6, w: 2.0e6, h: 2.0e6 };
                }
                let Some(d) = self.slots[i as usize].doc.as_deref() else { continue };
                let painter = Painter {
                    dom: &self.world.dom,
                    l: &d.layout,
                    scene: &scene,
                    shaper: &mut self.shaper,
                    ratio: self.screen.ratio,
                    screen,
                    images: &self.images,
                    dir: dir_of(&d.path),
                    missing: vec![],
                    focus,
                    focus_visible: self.focus.visible,
                    marked,
                    out: vec![],
                };
                let (items, lost) = painter.run();
                out.extend(items);
                missing.extend(lost);
            }
            if missing.is_empty() {
                break;
            }
            for m in missing {
                self.image(&m);
            }
        }
        self.paint_debug(&mut out);
        out
    }
    fn paint_debug(&self, out: &mut Vec<Item>) {
        let boxes = self.order.iter().filter_map(|i| self.slot(*i));
        if self.overlay.outlines {
            for d in boxes {
                for (b, x) in d.layout.boxes.iter().enumerate().filter(|b| b.1.node != NONE && b.1.css.display != Display::None) {
                    let _ = x;
                    out.push(debug_line(&d.layout.border_box(b), 0.0, 1.0, 0xffffff59));
                }
            }
        }
        if let Some(id) = self.alive(self.pointers[self.pointer].hover).filter(|_| self.overlay.target) {
            if let Some(d) = self.slot(self.world.dom.node(id).doc) {
                if let Some(b) = d.layout.of.get(id as usize).filter(|b| **b != NO_BOX) {
                    debug_box(&d.layout, *b, out);
                }
            }
        }
        if let Some(r) = self.focused().filter(|_| self.overlay.focus).and_then(|f| self.rect_of(f)) {
            out.push(debug_line(&r, 4.0, 2.0, 0xffffffff));
        }
    }
}

fn glyph_count(l: &crate::layout::Layout) -> u32 {
    let texts = l.boxes.iter().filter_map(|b| if let BoxKind::Lines(f) = &b.kind { Some(&f.texts) } else { None });
    texts.flatten().map(|t| t.glyphs.len() as u32).sum()
}

/// Число `tabindex` по правилам HTML.
fn tab_index(s: Option<&str>) -> Option<i64> {
    let s = s?.trim_start();
    let (sign, digits) = match s.as_bytes().first()? {
        b'-' => (-1, &s[1..]),
        b'+' => (1, &s[1..]),
        _ => (1, s),
    };
    let end = digits.bytes().take_while(|b| b.is_ascii_digit()).count();
    let n = digits[..end].parse::<i64>().ok()? * sign;
    (i32::MIN as i64..=i32::MAX as i64).contains(&n).then_some(n)
}

/// Начало числа, которое ещё не набрали: `-`, `1e`, `1e-`.
fn half_number(t: &str) -> bool {
    let head = t.strip_suffix(['-', '+']).unwrap_or(t).strip_suffix(['e', 'E']);
    matches!(t, "" | "-" | "+" | "." | "-." | "+.") || head.is_some_and(|n| n.parse::<f64>().is_ok())
}

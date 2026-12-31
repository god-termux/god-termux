//! Управление окном пальцами: касания, тачпад с курсором, прокрутка, правая
//! кнопка и увеличение. Точки приходят от угла вкладки, программе уходят команды.
use super::server::{Button, Command, Touch, WindowId};
use smithay::backend::input::AxisSource;
use std::time::{Duration, Instant};

pub const LONG_PRESS: Duration = Duration::from_millis(480);
const TAP: Duration = Duration::from_millis(250);
const DOUBLE_TAP: Duration = Duration::from_millis(280);
const TWO_FINGER_TAP: Duration = Duration::from_millis(350);
/// Насколько палец может сдвинуться, чтобы касание осталось тапом.
const SLOP: f32 = 8.0;
/// Изменение расстояния между пальцами, с которого начинается увеличение.
const SPREAD: f32 = 0.1;
const MAX_ZOOM: f32 = 6.0;
/// Ближе к краю курсор сдвигает увеличенную картинку.
const EDGE: f32 = 48.0;
/// Сколько места остаётся вокруг точки нажатия над клавиатурой.
const ROOM: f32 = 36.0;

type P = (f32, f32);

fn sub(a: P, b: P) -> P {
    (a.0 - b.0, a.1 - b.1)
}

fn len(p: P) -> f32 {
    p.0.hypot(p.1)
}

/// Где окно лежит во вкладке и сколько точек интерфейса в одной его точке.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub k: f32,
}

/// Окно меньше вкладки встаёт по центру, а больше — уменьшается до неё.
fn place((pw, ph): P, (w, h): P, unit: f32) -> Placement {
    let k = if w > 0.0 && h > 0.0 { unit.min(pw / w).min(ph / h) } else { unit };
    Placement { x: ((pw - w * k) / 2.0).max(0.0), y: ((ph - h * k) / 2.0).max(0.0), k }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hold {
    Still,
    Moving,
    /// Тачпад держит левую кнопку.
    Pressed,
    /// Долгое нажатие уже сработало.
    Done,
}

struct Finger {
    start: P,
    last: P,
    at: Instant,
    hold: Hold,
}

#[derive(Clone, Copy, PartialEq)]
enum Pair {
    Undecided,
    Scroll,
    Zoom,
}

struct Two {
    at: Instant,
    start: P,
    last: P,
    spread: f32,
    kind: Pair,
    still: bool,
    /// Куда попадёт правая кнопка.
    point: P,
}

pub struct Hand {
    id: WindowId,
    touchpad: bool,
    /// С лупой палец сначала целится, а нажимает там, где его подняли.
    aim: bool,
    tab: P,
    size: P,
    base: Placement,
    zoom: f32,
    pan: P,
    /// Насколько картинка поднята над прозрачной клавиатурой.
    lift: f32,
    /// Окно целиком помещалось над клавиатурой. Когда вырастет, подъём считается заново.
    fits: bool,
    /// Последнее нажатие в точках окна: программа не говорит, где у неё поле ввода.
    seen: Option<P>,
    /// Курсор тачпада в точках окна.
    cursor: Option<P>,
    finger: Option<Finger>,
    two: Option<Two>,
    /// Где стоял палец, когда к нему добавился второй.
    first: Option<P>,
    tapped: Option<Instant>,
    /// Нажатые кнопки настоящей мыши.
    mouse: u8,
    out: Vec<Command>,
}

impl Hand {
    pub fn new(id: WindowId) -> Self {
        Self {
            id,
            touchpad: false,
            aim: false,
            tab: (0.0, 0.0),
            size: (0.0, 0.0),
            base: Placement { x: 0.0, y: 0.0, k: 1.0 },
            zoom: 1.0,
            pan: (0.0, 0.0),
            lift: 0.0,
            fits: false,
            seen: None,
            cursor: None,
            finger: None,
            two: None,
            first: None,
            tapped: None,
            mouse: 0,
            out: Vec::new(),
        }
    }

    /// Запоминает размеры перед показом кадра. `unit` — точек интерфейса в точке окна.
    pub fn layout(&mut self, tab: P, size: P, unit: f32, touchpad: bool, lens: bool) -> Placement {
        self.aim = lens && !touchpad;
        if self.touchpad != touchpad {
            self.cancel();
            self.touchpad = touchpad;
        }
        (self.tab, self.size, self.base) = (tab, size, place(tab, size, unit));
        self.clamp();
        self.placement()
    }

    /// Поднимает картинку, если нажатое место закрыла клавиатура. `top` — её верх во вкладке.
    /// Место, которое и так видно, картинку не двигает.
    pub fn above(&mut self, top: Option<f32>) -> Placement {
        let Some(top) = top else {
            self.lift = 0.0;
            return self.placement();
        };
        // Под пальцем картинка стоит, а за курсором тачпада едет.
        if self.touchpad || (self.finger.is_none() && self.two.is_none() && self.mouse == 0) {
            let p = self.placement();
            let (start, high) = (p.y + self.lift, self.size.1 * p.k);
            let was = if std::mem::replace(&mut self.fits, high <= top) { 0.0 } else { self.lift };
            self.lift = if self.fits {
                (start - (top - high) / 2.0).max(0.0)
            } else {
                let room = ROOM.min(top / 3.0);
                let near = self.cursor().or(self.seen).map_or(was, |at| {
                    let y = start + at.1 * p.k;
                    was.max(y + room - top).min(y - room)
                });
                near.min(start + high - top).max(0.0)
            };
        }
        self.placement()
    }

    fn placement(&self) -> Placement {
        let (b, z) = (self.base, self.zoom);
        Placement { x: b.x * z + self.pan.0, y: b.y * z + self.pan.1 - self.lift, k: b.k * z }
    }

    fn inside(&self, p: P) -> P {
        let at = self.placement();
        ((p.0 - at.x) / at.k, (p.1 - at.y) / at.k)
    }

    pub fn commands(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.out)
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn active(&self) -> bool {
        self.finger.is_some()
    }

    pub fn paired(&self) -> bool {
        self.two.is_some()
    }

    /// Курсор в точках окна. Его видно только в режиме тачпада.
    pub fn cursor(&self) -> Option<P> {
        self.touchpad.then(|| self.cursor.unwrap_or((self.size.0 / 2.0, self.size.1 / 2.0)))
    }

    /// Куда смотрит лупа, в точках вкладки.
    pub fn look(&self) -> Option<P> {
        let at = self.placement();
        match self.cursor() {
            Some(c) => Some((at.x + c.0 * at.k, at.y + c.1 * at.k)),
            None => self.finger.as_ref().map(|f| f.last),
        }
    }

    fn touch(&mut self, phase: Touch, p: P) {
        let (x, y) = self.inside(p);
        self.out.push(Command::Touch(self.id, phase, x.into(), y.into()));
    }

    fn point(&mut self, (x, y): P) {
        self.out.push(Command::Point(self.id, x.into(), y.into()));
    }

    fn button(&mut self, button: Button, pressed: bool) {
        self.out.push(Command::Button(self.id, button, pressed));
    }

    /// Нажатие в точке вкладки, а у тачпада — под курсором.
    pub fn click(&mut self, button: Button, p: P) {
        let at = self.cursor().unwrap_or_else(|| self.inside(p));
        self.point(at);
        self.button(button, true);
        self.button(button, false);
    }

    /// Настоящая мышь над окном: указатель рисует Android.
    pub fn hover(&mut self, p: P) {
        let at = self.inside(p);
        if self.touchpad {
            self.cursor = Some(at);
        }
        self.point(at);
    }

    /// Кнопка настоящей мыши.
    pub fn press(&mut self, button: Button, pressed: bool, p: P) {
        self.hover(p);
        self.seen = Some(self.inside(p));
        self.button(button, pressed);
        let bit = 1 << (button as u32 - Button::Left as u32);
        self.mouse = if pressed { self.mouse | bit } else { self.mouse & !bit };
    }

    /// Держит ли мышь кнопку, нажатую в этом окне.
    pub fn grabbed(&self) -> bool {
        self.mouse != 0
    }

    pub fn wheel(&mut self, p: P, (dx, dy): P, source: AxisSource) {
        let (x, y) = self.cursor().unwrap_or_else(|| self.inside(p));
        self.out.push(Command::Scroll(self.id, x.into(), y.into(), dx.into(), dy.into(), source));
    }

    pub fn down(&mut self, p: P, now: Instant) {
        let mut hold = Hold::Still;
        if let Some(cursor) = self.cursor() {
            if self.tapped.take().is_some_and(|t| now.duration_since(t) < DOUBLE_TAP) {
                self.point(cursor);
                self.button(Button::Left, true);
                hold = Hold::Pressed;
            }
        }
        self.finger = Some(Finger { start: p, last: p, at: now, hold });
    }

    pub fn moved(&mut self, p: P) {
        let Some(f) = &mut self.finger else { return };
        let step = sub(p, std::mem::replace(&mut f.last, p));
        if self.aim {
            return;
        }
        let start = f.start;
        let began = f.hold == Hold::Still && len(sub(p, start)) > SLOP;
        if began {
            f.hold = Hold::Moving;
        }
        let hold = f.hold;
        if self.touchpad {
            return self.move_cursor(step);
        }
        // До сдвига программа ничего не знает о касании: оно может оказаться
        // правой кнопкой или началом жеста двумя пальцами.
        if began {
            self.touch(Touch::Down, start);
        }
        if hold == Hold::Moving {
            self.touch(Touch::Move, p);
        }
    }

    pub fn up(&mut self, now: Instant) {
        let Some(f) = self.finger.take() else { return };
        match (f.hold, self.touchpad) {
            (Hold::Moving, false) => self.touch(Touch::Up, f.last),
            (Hold::Still, false) => {
                let at = if self.aim { f.last } else { f.start };
                self.seen = Some(self.inside(at));
                self.touch(Touch::Down, at);
                self.touch(Touch::Up, at);
            }
            (Hold::Pressed, _) => self.button(Button::Left, false),
            (Hold::Still, true) if now.duration_since(f.at) < TAP => {
                self.click(Button::Left, f.start);
                self.tapped = Some(now);
            }
            _ => {}
        }
    }

    pub fn cancel(&mut self) {
        let Some(f) = self.finger.take() else { return };
        self.first = Some(f.start);
        match (f.hold, self.touchpad) {
            (Hold::Moving, false) => self.touch(Touch::Cancel, f.last),
            (Hold::Pressed, _) => self.button(Button::Left, false),
            _ => {}
        }
    }

    /// Палец, поставленный в `at`, стоит на месте. Возвращает, сработало ли нажатие.
    pub fn held(&mut self, at: Instant) -> bool {
        if self.aim {
            return false;
        }
        let Some(f) = self.finger.as_mut().filter(|f| f.at == at && f.hold == Hold::Still) else { return false };
        let start = f.start;
        if let Some(cursor) = self.touchpad.then(|| self.cursor()).flatten() {
            self.finger.as_mut().unwrap().hold = Hold::Pressed;
            self.point(cursor);
            self.button(Button::Left, true);
        } else {
            self.finger.as_mut().unwrap().hold = Hold::Done;
            self.click(Button::Right, start);
        }
        true
    }

    pub fn two_down(&mut self, center: P, now: Instant) {
        self.cancel();
        let kind = if self.zoom > 1.01 { Pair::Zoom } else { Pair::Undecided };
        let point = self.first.take().unwrap_or(center);
        self.two = Some(Two { at: now, start: center, last: center, spread: 1.0, kind, still: true, point });
    }

    /// `delta` — на какую долю разошлись пальцы с прошлого раза.
    pub fn two_moved(&mut self, center: P, delta: f32) {
        let Some(two) = &mut self.two else { return };
        let step = sub(center, std::mem::replace(&mut two.last, center));
        two.spread *= 1.0 + delta;
        let spread = (two.spread - 1.0).abs() > SPREAD;
        let far = len(sub(center, two.start)) > SLOP;
        two.still &= !spread && !far;
        if two.kind == Pair::Undecided {
            two.kind = match (spread, far) {
                (true, _) => Pair::Zoom,
                (_, true) => Pair::Scroll,
                _ => return,
            };
        }
        let point = two.point;
        if two.kind == Pair::Zoom {
            self.pan = (self.pan.0 + step.0, self.pan.1 + step.1);
            self.zoom_by(center, 1.0 + delta);
        } else {
            let k = self.placement().k;
            self.wheel(point, (-step.0 / k, -step.1 / k), AxisSource::Finger);
        }
    }

    pub fn two_up(&mut self, now: Instant) {
        self.first = None;
        let Some(two) = self.two.take() else { return };
        if two.still && now.duration_since(two.at) < TWO_FINGER_TAP {
            return self.click(Button::Right, two.point);
        }
        match two.kind {
            Pair::Scroll => self.out.push(Command::ScrollEnd(self.id)),
            Pair::Zoom if self.zoom < 1.08 => self.reset_zoom(),
            _ => {}
        }
    }

    /// Увеличивает так, чтобы место под точкой `at` осталось под ней.
    pub fn zoom_by(&mut self, at: P, factor: f32) {
        let old = self.zoom;
        self.zoom = (old * factor).clamp(1.0, MAX_ZOOM);
        let grow = self.zoom / old;
        let y = at.1 + self.lift;
        self.pan = (at.0 - (at.0 - self.pan.0) * grow, y - (y - self.pan.1) * grow);
        self.clamp();
    }

    pub fn reset_zoom(&mut self) {
        (self.zoom, self.pan) = (1.0, (0.0, 0.0));
    }

    fn clamp(&mut self) {
        let limit = |v: f32, side: f32| v.clamp(-(self.zoom - 1.0) * side.max(0.0), 0.0);
        self.pan = (limit(self.pan.0, self.tab.0), limit(self.pan.1, self.tab.1));
    }

    fn move_cursor(&mut self, step: P) {
        let Some((x, y)) = self.cursor() else { return };
        // Медленное движение точное, быстрое переносит курсор через всё окно.
        let gain = match len(step) {
            s if s > 9.0 => 2.4,
            s if s > 3.0 => 1.8,
            _ => 1.2,
        } / self.placement().k;
        // Меню маленького окна выходит за его край, поэтому курсору доступна вся вкладка.
        let b = self.base;
        let limit = |v: f32, start: f32, side: f32| {
            let first = -start / b.k;
            v.clamp(first, (first + side / b.k - 1.0).max(first))
        };
        let at = (limit(x + step.0 * gain, b.x, self.tab.0), limit(y + step.1 * gain, b.y, self.tab.1));
        self.cursor = Some(at);
        self.point(at);
        if self.zoom > 1.01 {
            let p = self.placement();
            let pull = |v: f32, side: f32| {
                let edge = EDGE.min(side / 3.0);
                (edge - v).max(0.0) - (v - (side - edge)).max(0.0)
            };
            self.pan.0 += pull(p.x + at.0 * p.k, self.tab.0);
            self.pan.1 += pull(p.y + at.1 * p.k, self.tab.1);
            self.clamp();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Вкладка 400×800, окно 800×1600 точек, половина точки интерфейса на точку окна.
    fn hand(touchpad: bool) -> Hand {
        let mut hand = Hand::new(7);
        hand.layout((400.0, 800.0), (800.0, 1600.0), 0.5, touchpad, false);
        hand
    }

    fn after(t: Instant, ms: u64) -> Instant {
        t + Duration::from_millis(ms)
    }

    fn click(button: Button, x: f64, y: f64) -> [Command; 3] {
        [Command::Point(7, x, y), Command::Button(7, button, true), Command::Button(7, button, false)]
    }

    /// Клавиатура закрыла низ вкладки с 500.
    #[test]
    fn tapped_place_stays_above_the_keyboard() {
        let now = Instant::now();
        let mut h = hand(false);
        let tap = |h: &mut Hand, y: f32| {
            h.down((100.0, y), now);
            h.up(now);
            h.commands()
        };
        assert_eq!(h.above(Some(500.0)).y, 0.0, "нажатия ещё не было");
        tap(&mut h, 700.0);
        assert_eq!(h.above(Some(500.0)).y, 500.0 - ROOM - 700.0);
        // Касание попадает туда, где картинка видна, а видимое место её не двигает.
        let at = h.placement().y;
        assert!(tap(&mut h, 300.0).contains(&Command::Touch(7, Touch::Down, 200.0, f64::from((300.0 - at) * 2.0))));
        assert_eq!(h.above(Some(500.0)).y, at);
        // Ниже края окна картинка не уходит, у верхнего края возвращается.
        tap(&mut h, 499.0);
        h.above(Some(500.0));
        tap(&mut h, 499.0);
        assert_eq!(h.above(Some(500.0)).y, -300.0);
        tap(&mut h, 1.0);
        assert!(h.above(Some(500.0)).y > -300.0);
        assert_eq!(h.above(None), Placement { x: 0.0, y: 0.0, k: 0.5 });
        // Под пальцем картинка стоит, маленькое окно целиком встаёт над клавиатурой.
        tap(&mut h, 700.0);
        h.down((100.0, 100.0), now);
        assert_eq!(h.above(Some(500.0)).y, 0.0);
        let mut small = Hand::new(7);
        small.layout((400.0, 800.0), (200.0, 400.0), 0.5, false, false);
        assert_eq!(small.above(Some(500.0)).y, 150.0);
        // Окно выросло, а нажатое место видно и так: верх окна не прячется.
        tap(&mut small, 200.0);
        small.layout((400.0, 800.0), (800.0, 1600.0), 0.5, false, false);
        assert_eq!(small.above(Some(500.0)).y, 0.0);
        // Курсор тачпада виден всегда.
        let mut pad = hand(true);
        pad.down((100.0, 100.0), now);
        (0..60).for_each(|i| pad.moved((100.0, 100.0 + i as f32 * 12.0)));
        let p = pad.above(Some(500.0));
        assert!(p.y + pad.cursor().unwrap().1 * p.k <= 500.0 && p.y < 0.0);
    }

    #[test]
    fn windows_fit_their_tab() {
        // Занимает вкладку целиком, маленькое по центру, широкое уменьшено.
        assert_eq!(place((390.0, 700.0), (520.0, 700.0 / 0.75), 0.75), Placement { x: 0.0, y: 0.0, k: 0.75 });
        assert_eq!(place((390.0, 700.0), (120.0, 200.0), 0.75), Placement { x: 150.0, y: 275.0, k: 0.75 });
        assert_eq!(place((390.0, 700.0), (1300.0, 1000.0), 0.75), Placement { x: 0.0, y: 200.0, k: 0.3 });
        assert_eq!(place((390.0, 700.0), (0.0, 0.0), 0.75).k, 0.75);
    }

    #[test]
    fn real_mouse_goes_straight_to_the_window() {
        for touchpad in [false, true] {
            let mut h = hand(touchpad);
            h.hover((10.0, 20.0));
            h.press(Button::Right, true, (10.0, 20.0));
            assert!(h.grabbed());
            h.hover((30.0, 20.0));
            h.press(Button::Right, false, (30.0, 20.0));
            assert!(!h.grabbed() && !h.active());
            let (point, button) = (|x| Command::Point(7, x, 40.0), |down| Command::Button(7, Button::Right, down));
            assert_eq!(h.commands(), [point(20.0), point(20.0), button(true), point(60.0), point(60.0), button(false)]);
            assert_eq!(h.cursor(), touchpad.then_some((60.0, 40.0)));
        }
    }

    #[test]
    fn direct_touch() {
        let (mut h, t) = (hand(false), Instant::now());
        // Тап доходит после отпускания.
        h.down((100.0, 200.0), t);
        h.moved((103.0, 200.0));
        assert!(h.commands().is_empty());
        h.up(after(t, 100));
        let touch = |phase, x, y| Command::Touch(7, phase, x, y);
        assert_eq!(h.commands(), [touch(Touch::Down, 200.0, 400.0), touch(Touch::Up, 200.0, 400.0)]);
        // Движение начинается с места касания.
        h.down((100.0, 200.0), t);
        h.moved((100.0, 230.0));
        h.up(after(t, 100));
        assert_eq!(
            h.commands(),
            [touch(Touch::Down, 200.0, 400.0), touch(Touch::Move, 200.0, 460.0), touch(Touch::Up, 200.0, 460.0)]
        );
        // Долгое нажатие — правая кнопка, и только она.
        h.down((10.0, 20.0), t);
        assert!(!h.held(after(t, 1)), "чужой таймер");
        assert!(h.held(t));
        h.moved((90.0, 90.0));
        h.up(after(t, 900));
        assert_eq!(h.commands(), click(Button::Right, 20.0, 40.0));
        // С лупой палец целится: нажатие одно и там, где палец подняли.
        h.layout((400.0, 800.0), (800.0, 1600.0), 0.5, false, true);
        h.down((10.0, 20.0), t);
        h.moved((90.0, 100.0));
        assert!(!h.held(t) && h.look() == Some((90.0, 100.0)) && h.commands().is_empty());
        h.up(after(t, 3000));
        assert_eq!(h.commands(), [touch(Touch::Down, 180.0, 200.0), touch(Touch::Up, 180.0, 200.0)]);
        h.layout((400.0, 800.0), (800.0, 1600.0), 0.5, false, false);
        // Сдвинутый палец не держит.
        h.down((10.0, 20.0), t);
        h.moved((60.0, 20.0));
        assert!(!h.held(t));
        h.cancel();
        assert_eq!(h.commands().last(), Some(&touch(Touch::Cancel, 120.0, 40.0)));
    }

    #[test]
    fn two_fingers() {
        let (mut h, t) = (hand(false), Instant::now());
        // Быстрый тап двумя пальцами: правая кнопка там, где первый палец.
        h.down((50.0, 50.0), t);
        h.two_down((80.0, 50.0), after(t, 30));
        h.two_moved((82.0, 50.0), 0.01);
        h.two_up(after(t, 200));
        assert_eq!(h.commands(), click(Button::Right, 100.0, 100.0));
        // Прокрутка: пальцы вверх — страница вниз.
        h.two_down((100.0, 400.0), t);
        h.two_moved((100.0, 390.0), 0.0);
        h.two_moved((100.0, 380.0), 0.0);
        h.two_up(after(t, 200));
        let scroll = Command::Scroll(7, 200.0, 800.0, 0.0, 20.0, AxisSource::Finger);
        assert_eq!(h.commands(), [scroll.clone(), scroll, Command::ScrollEnd(7)]);
        assert_eq!(h.zoom(), 1.0);
        // Щипок увеличивает только картинку: место между пальцами остаётся на месте.
        let before = h.inside((100.0, 400.0));
        h.two_down((100.0, 400.0), t);
        h.two_moved((100.0, 400.0), 1.0);
        h.two_up(after(t, 200));
        assert!(h.commands().is_empty());
        assert_eq!(h.zoom(), 2.0);
        assert_eq!(h.inside((100.0, 400.0)), before);
        // Картинку нельзя увести за край вкладки.
        h.two_down((100.0, 400.0), t);
        h.two_moved((900.0, 1900.0), 0.0);
        h.two_up(after(t, 200));
        assert_eq!(h.placement(), Placement { x: 0.0, y: 0.0, k: 1.0 });
        h.reset_zoom();
        assert_eq!(h.placement().k, 0.5);
    }

    #[test]
    fn touchpad() {
        let (mut h, t) = (hand(true), Instant::now());
        assert_eq!(h.cursor(), Some((400.0, 800.0)));
        // Палец двигает курсор, а не нажимает.
        h.down((10.0, 10.0), t);
        h.moved((12.0, 10.0));
        h.moved((30.0, 10.0));
        h.up(after(t, 100));
        let x = 400.0 + 2.0 * 1.2 / 0.5 + 18.0 * 2.4 / 0.5;
        assert_eq!(h.commands().len(), 2);
        assert!((h.cursor().unwrap().0 - x).abs() < 0.01);
        // Тап — клик под курсором, второе касание сразу за ним тащит.
        let (x, y) = h.cursor().map(|c| (f64::from(c.0), f64::from(c.1))).unwrap();
        h.down((300.0, 700.0), t);
        h.up(after(t, 80));
        assert_eq!(h.commands(), click(Button::Left, x, y));
        h.down((300.0, 700.0), after(t, 200));
        assert_eq!(h.commands(), [Command::Point(7, x, y), Command::Button(7, Button::Left, true)]);
        h.up(after(t, 600));
        assert_eq!(h.commands(), [Command::Button(7, Button::Left, false)]);
        // Удержание тоже тащит, а два пальца нажимают правую кнопку под курсором.
        h.down((300.0, 700.0), after(t, 2000));
        assert!(h.held(after(t, 2000)));
        h.cancel();
        assert_eq!(h.commands().last(), Some(&Command::Button(7, Button::Left, false)));
        h.two_down((80.0, 50.0), t);
        h.two_up(after(t, 100));
        assert_eq!(h.commands(), click(Button::Right, x, y));
        // Курсор не выходит за окно и тянет за собой увеличенную картинку.
        h.zoom_by((200.0, 400.0), 1.5);
        h.down((0.0, 0.0), t);
        (0..60).for_each(|i| h.moved((i as f32 * 20.0, i as f32 * 40.0)));
        assert_eq!(h.cursor(), Some((799.0, 1599.0)));
        // У маленького окна курсор доходит до края вкладки.
        let mut small = Hand::new(7);
        small.layout((400.0, 800.0), (200.0, 400.0), 0.5, true, false);
        small.down((0.0, 0.0), t);
        (0..60).for_each(|i| small.moved((i as f32 * -20.0, 0.0)));
        assert_eq!(small.cursor(), Some((-300.0, 200.0)));
        let p = h.placement();
        assert!((p.x + 800.0 * p.k - 400.0).abs() < 0.01 && (p.y + 1600.0 * p.k - 800.0).abs() < 0.01, "{p:?}");
    }
}

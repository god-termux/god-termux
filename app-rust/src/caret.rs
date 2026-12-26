//! Мигающий курсор полей ввода. Таймер есть только у поля, которое сейчас на экране.
use gpui::{prelude::*, AnyElement, App, Context, StyledText, Window};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};

const HALF: Duration = Duration::from_millis(530);
/// Чётное число: через 20 секунд без ввода курсор остаётся видимым, и кадры больше не нужны.
const FLIPS: u8 = 38;

struct Pulse {
    text: u64,
    typed: Instant,
    flips: u8,
    on: bool,
    running: bool,
}

impl Pulse {
    fn new(text: u64) -> Self {
        Self { text, typed: Instant::now(), flips: 0, on: true, running: false }
    }
    /// Во время набора курсор горит ровно.
    fn typed(&mut self, text: u64, now: Instant) {
        if self.text != text {
            (self.text, self.typed, self.flips, self.on) = (text, now, 0, true);
        }
    }
    /// Нужен ли новый таймер.
    fn start(&mut self) -> bool {
        self.flips < FLIPS && !std::mem::replace(&mut self.running, true)
    }
    /// Сменился ли вид курсора.
    fn tick(&mut self, now: Instant) -> bool {
        if now.duration_since(self.typed) < HALF {
            return false;
        }
        self.flips += 1;
        self.on = !self.on;
        self.running = self.flips < FLIPS;
        true
    }
    fn run(cx: &mut Context<Self>) {
        #[cfg(test)]
        TIMERS.with(|t| t.set(t.get() + 1));
        cx.spawn(async move |weak, cx| loop {
            cx.background_executor().timer(HALF).await;
            let next = weak.update(cx, |p, cx| {
                if p.tick(Instant::now()) {
                    cx.notify();
                }
                p.running
            });
            // Поля больше нет на экране или ввод затих.
            if !next.unwrap_or(false) {
                #[cfg(test)]
                TIMERS.with(|t| t.set(t.get() - 1));
                break;
            }
        })
        .detach();
    }
}

#[cfg(test)]
thread_local! {
    /// Работающие таймеры.
    pub static TIMERS: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

#[derive(IntoElement)]
struct Caret {
    text: u64,
    paint: Box<dyn FnOnce(bool, &mut Window, &mut App) -> AnyElement>,
}

impl RenderOnce for Caret {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = self.text;
        let pulse = window.use_keyed_state("caret", cx, |_, _| Pulse::new(text));
        let on = pulse.update(cx, |p, cx| {
            p.typed(text, Instant::now());
            if p.start() {
                Pulse::run(cx);
            }
            p.on
        });
        (self.paint)(on, window, cx)
    }
}

/// Рисует поле с курсором: `true`, когда он горит. Новое значение `key` зажигает его.
pub fn blink(key: impl Hash, paint: impl FnOnce(bool, &mut Window, &mut App) -> AnyElement + 'static) -> AnyElement {
    let mut hash = DefaultHasher::new();
    key.hash(&mut hash);
    Caret { text: hash.finish(), paint: Box::new(paint) }.into_any_element()
}

/// Текст с курсором после `before`. Место под курсор занято всегда, поэтому строки не прыгают.
pub fn line(before: &str, after: &str) -> AnyElement {
    const MARK: &str = "│";
    let shown = format!("{before}{MARK}{after}");
    let place = before.len()..before.len() + MARK.len();
    blink(before, move |on, _, _| {
        // Прозрачный `color` GPUI смешал бы с цветом текста, и курсор остался бы виден.
        let hidden = gpui::HighlightStyle { fade_out: Some(1.0), ..Default::default() };
        StyledText::new(shown).with_highlights((!on).then_some((place, hidden))).into_any_element()
    })
}

#[test]
fn caret_blinks_stays_lit_while_typing_and_rests() {
    let mut p = Pulse::new(1);
    let t = p.typed;
    assert!(p.start() && !p.start(), "один таймер на поле");
    assert!(!p.tick(t + HALF / 2) && p.on);
    assert!(p.tick(t + HALF) && !p.on);
    // Новая буква сразу зажигает курсор и откладывает мигание.
    p.typed(2, t + HALF);
    assert!(p.on && !p.tick(t + HALF * 3 / 2) && p.on);
    let mut now = t + HALF * 2;
    let mut flips = 0;
    while p.running {
        assert!(p.tick(now));
        now += HALF;
        flips += 1;
    }
    assert_eq!(flips, FLIPS);
    assert!(p.on, "затихший курсор виден");
    p.typed(2, now);
    assert!(!p.start(), "без ввода таймер не возвращается");
    p.typed(3, now);
    assert!(p.start());
}

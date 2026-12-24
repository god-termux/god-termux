//! Переходы и анимации одного элемента.
use crate::cascade::{frame_sets, Rules};
use crate::css::Screen;
use crate::easing::Easing;
use crate::style::{AnimDirection, FillMode, PlayState, Prop, Set, Style, Transited};
use crate::value::align_transforms;
use std::sync::Arc;

#[derive(Clone, Debug)]
struct Transit {
    prop: Prop,
    from: Set,
    goal: Set,
    /// Значение из каскада, к которому идёт переход.
    end: Set,
    reversing_start: Set,
    shortening: f32,
    delay: f64,
    duration: f64,
    elapsed: f64,
    easing: Easing,
}

/// Кадр: место, значения и своя кривая.
type Frame = (f32, Vec<Set>, Option<Easing>);

#[derive(Clone, Debug)]
struct Anim {
    index: usize,
    name: Arc<str>,
    time: f64,
    delay: f64,
    duration: f64,
    count: f64,
    direction: AnimDirection,
    fill: FillMode,
    paused: bool,
    easing: Easing,
    phase: u8,
    iteration: f64,
    frames: Vec<Frame>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MotionEvent {
    TransitionEnd,
    AnimationStart,
    AnimationIteration,
    AnimationEnd,
}

/// Событие: вид, имя свойства или анимации, секунды.
pub type Fired = (MotionEvent, Arc<str>, f32);

#[derive(Clone, Debug, Default)]
pub struct Motion {
    transits: Vec<Transit>,
    anims: Vec<Anim>,
}

fn item<T: Clone>(list: &[T], i: usize) -> Option<T> {
    (!list.is_empty()).then(|| list[i % list.len()].clone())
}

fn setting(s: &Style, p: Prop) -> Option<(f64, f64, Easing)> {
    // Побеждает последнее совпадение в списке.
    let i = s.transition_property.iter().rposition(|t| *t == Transited::All || *t == Transited::One(p))?;
    Some((
        item(&s.transition_duration, i)?.max(0.0) as f64,
        item(&s.transition_delay, i)? as f64,
        item(&s.transition_timing, i)?,
    ))
}

fn has_settings(s: &Style) -> bool {
    s.transition_duration.iter().chain(s.transition_delay.iter()).any(|t| *t != 0.0)
}

impl Transit {
    fn progress(&self) -> f32 {
        let active = self.elapsed - self.delay;
        if active < 0.0 {
            return if matches!(self.easing, Easing::Steps(..)) { 0.0 } else { self.easing.at(0.0, true) };
        }
        let x = if self.duration > 0.0 { (active / self.duration).min(1.0) } else { 1.0 };
        self.easing.at(x as f32, false)
    }
    fn now(&self) -> Set {
        self.from.lerp(&self.goal, self.progress()).unwrap_or_else(|| self.goal.clone())
    }
}

/// Пара значений, готовая к смешиванию, если их можно смешать.
fn pair(from: &Set, to: &Set, size: (f32, f32)) -> Option<(Set, Set)> {
    if let (Set::Transform(a), Set::Transform(b)) = (from, to) {
        if let Some((a, b)) = align_transforms(a, b, size.0, size.1) {
            a.last()?;
            let (a, b) = (Set::Transform(a), Set::Transform(b));
            a.lerp(&b, 0.5)?;
            return Some((a, b));
        }
    }
    from.lerp(to, 0.5)?;
    Some((from.clone(), to.clone()))
}

impl Motion {
    pub fn is_empty(&self) -> bool {
        self.transits.is_empty() && self.anims.is_empty()
    }
    /// Идёт ли что-нибудь, что меняет кадр. Бесконечная анимация без
    /// длительности даёт 0 × ∞, то есть не число, и сразу закончена.
    pub fn running(&self) -> bool {
        !self.transits.is_empty() || self.anims.iter().any(|a| !a.paused && (a.time < a.delay || a.time < a.delay + a.duration * a.count))
    }

    /// Идёт только то, что само не кончится: значки загрузки и подобное.
    pub fn endless(&self) -> bool {
        self.transits.is_empty() && self.anims.iter().all(|a| a.paused || a.time >= a.delay && (a.count.is_infinite() || a.time >= a.delay + a.duration * a.count))
    }

    /// Каскад дал новый стиль. `shown` это то, что было видно до этого.
    pub fn restyle(&mut self, old: &Style, shown: &Style, new: &Style, rendered: bool, size: (f32, f32)) {
        if self.transits.is_empty() && !has_settings(new) {
            return;
        }
        let can = has_settings(new);
        for p in Prop::ALL {
            let running = self.transits.iter().position(|t| t.prop == *p);
            if running.is_none() && (!can || old.same(new, *p)) {
                continue;
            }
            let after = new.get(*p);
            let before = if running.is_some() { shown.get(*p) } else { old.get(*p) };
            let set = setting(new, *p);
            let mut shortening = 1.0;
            let mut reversing_start = before.clone();
            if let Some(i) = running {
                if set.is_some() && rendered && self.transits[i].end == after {
                    continue;
                }
                let t = self.transits.remove(i);
                // Обратный переход короче на пройденную часть.
                if t.reversing_start == after {
                    shortening = (t.progress() * t.shortening + 1.0 - t.shortening).abs().clamp(0.0, 1.0);
                    reversing_start = t.end;
                }
            }
            let Some((duration, delay, easing)) = set else { continue };
            if !rendered || duration + delay <= 0.0 || before == after {
                continue;
            }
            let Some((from, goal)) = pair(&before, &after, size) else { continue };
            self.transits.push(Transit {
                prop: *p,
                from,
                goal,
                end: after,
                reversing_start,
                shortening,
                delay: if delay < 0.0 { delay * shortening as f64 } else { delay },
                duration: duration * shortening as f64,
                elapsed: 0.0,
                easing,
            });
        }
    }

    /// Приводит анимации к списку `animation-name` стиля.
    pub fn sync(&mut self, s: &Style, parent: Option<&Style>, rules: &Rules, screen: &Screen, rem: f32, rendered: bool) {
        if s.animation_name.is_empty() && self.anims.is_empty() {
            return;
        }
        let old = std::mem::take(&mut self.anims);
        if !rendered {
            return;
        }
        for (i, name) in s.animation_name.iter().enumerate() {
            if name.is_empty() || &**name == "none" {
                continue;
            }
            let before = old.iter().find(|a| a.index == i && a.name == *name);
            let mut frames: Vec<Frame> = Vec::new();
            for f in rules.keyframes(name).map_or(&[][..], |k| &k.frames) {
                let sets = frame_sets(&f.decls, s, parent, screen, rem);
                match frames.iter_mut().find(|x| x.0 == f.at) {
                    Some(x) => {
                        for v in sets {
                            x.1.retain(|o| o.prop() != v.prop());
                            x.1.push(v);
                        }
                        x.2 = f.easing.clone().or(x.2.take());
                    }
                    None => frames.push((f.at, sets, f.easing.clone())),
                }
            }
            frames.sort_by(|a, b| a.0.total_cmp(&b.0));
            self.anims.push(Anim {
                index: i,
                name: name.clone(),
                time: before.map_or(0.0, |b| b.time),
                delay: item(&s.animation_delay, i).unwrap_or(0.0) as f64,
                duration: item(&s.animation_duration, i).unwrap_or(0.0) as f64,
                count: item(&s.animation_count, i).unwrap_or(1.0) as f64,
                direction: item(&s.animation_direction, i).unwrap_or(AnimDirection::Normal),
                fill: item(&s.animation_fill, i).unwrap_or(FillMode::None),
                paused: item(&s.animation_play, i) == Some(PlayState::Paused),
                easing: item(&s.animation_timing, i).unwrap_or(Easing::EASE),
                phase: before.map_or(0, |b| b.phase),
                iteration: before.map_or(0.0, |b| b.iteration),
                frames,
            });
        }
    }

    pub fn stop(&mut self) {
        self.transits.clear();
        self.anims.clear();
    }

    /// Двигает время.
    pub fn advance(&mut self, dt: f64, out: &mut Vec<Fired>) {
        self.transits.retain_mut(|t| {
            t.elapsed += dt;
            let done = t.elapsed >= t.delay + t.duration;
            if done {
                out.push((MotionEvent::TransitionEnd, t.prop.name().into(), t.duration as f32));
            }
            !done
        });
        for a in &mut self.anims {
            if !a.paused {
                a.time += dt;
            }
            let active = a.duration * a.count;
            let local = a.time - a.delay;
            // NaN это нулевая длительность без конца: такая анимация уже прошла.
            let phase = if local < 0.0 { 0 } else if local < active { 1 } else { 2 };
            let iteration = if phase == 1 && a.duration > 0.0 { (local / a.duration).floor() } else { 0.0 };
            if a.phase == 0 && phase != 0 {
                out.push((MotionEvent::AnimationStart, a.name.clone(), 0.0));
            }
            if a.phase == 1 && phase == 1 && iteration > a.iteration {
                out.push((MotionEvent::AnimationIteration, a.name.clone(), (iteration * a.duration) as f32));
            }
            if a.phase != 2 && phase == 2 {
                out.push((MotionEvent::AnimationEnd, a.name.clone(), if active.is_nan() { 0.0 } else { active as f32 }));
            }
            (a.phase, a.iteration) = (phase, iteration);
        }
    }

    /// Значения этого кадра поверх стиля из каскада.
    pub fn values(&self, base: &Style, size: (f32, f32)) -> Vec<Set> {
        let mut out: Vec<Set> = Vec::new();
        let mut put = |s: Set| {
            out.retain(|o: &Set| o.prop() != s.prop());
            out.push(s);
        };
        for a in &self.anims {
            let Some(x) = a.progress() else { continue };
            let mut props: Vec<Prop> = a.frames.iter().flat_map(|f| f.1.iter().map(Set::prop)).collect();
            props.sort();
            props.dedup();
            for p in props {
                // Без 0% или 100% край берётся у самого элемента.
                let (mut low, mut high): (Option<(&Frame, &Set)>, Option<(&Frame, &Set)>) = (None, None);
                for f in &a.frames {
                    let Some(v) = f.1.iter().find(|s| s.prop() == p) else { continue };
                    if f.0 < 1.0 && f.0 <= x {
                        low = Some((f, v));
                    } else if high.is_none() {
                        high = Some((f, v));
                    }
                }
                let own = base.get(p);
                let (x0, from) = low.map_or((0.0, &own), |(f, v)| (f.0, v));
                let (x1, to) = high.map_or((1.0, &own), |(f, v)| (f.0, v));
                let local = if x1 > x0 { (x - x0) / (x1 - x0) } else { 1.0 };
                let easing = low.and_then(|(f, _)| f.2.as_ref()).unwrap_or(&a.easing);
                let t = easing.at(local, false);
                let mixed = pair(from, to, size).and_then(|(f, g)| f.lerp(&g, t));
                // Свойства без промежуточных значений анимация не меняет.
                if let Some(v) = mixed {
                    put(v);
                } else if own.lerp(&own, 0.5).is_some() {
                    put(if t < 0.5 { from.clone() } else { to.clone() });
                }
            }
        }
        for t in &self.transits {
            put(t.now());
        }
        out
    }
}

impl Anim {
    fn progress(&self) -> Option<f32> {
        let active = self.duration * self.count;
        let local = self.time - self.delay;
        let over = !(local < active) && local >= 0.0;
        let total = if local < 0.0 {
            if !matches!(self.fill, FillMode::Backwards | FillMode::Both) {
                return None;
            }
            0.0
        } else if !over {
            if self.duration > 0.0 { local / self.duration } else { self.count }
        } else {
            if !matches!(self.fill, FillMode::Forwards | FillMode::Both) {
                return None;
            }
            if self.count.is_infinite() { 1.0 } else { self.count }
        };
        let mut iteration = total.floor();
        let mut x = total - iteration;
        if x == 0.0 && total > 0.0 && over {
            x = 1.0;
            iteration -= 1.0;
        }
        let odd = iteration % 2.0 != 0.0;
        let back = match self.direction {
            AnimDirection::Normal => false,
            AnimDirection::Reverse => true,
            AnimDirection::Alternate => odd,
            AnimDirection::AlternateReverse => !odd,
        };
        Some(if back { 1.0 - x } else { x } as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{Color, Rgba};
    fn style(opacity: f32) -> Style {
        let mut s = Style::initial();
        s.opacity = opacity;
        s.transition_duration = Arc::new(vec![1.0]);
        s.transition_timing = Arc::new(vec![Easing::Bezier(0.0, 0.0, 1.0, 1.0)]);
        s
    }
    fn opacity(m: &Motion, s: &Style) -> f32 {
        let mut s = s.clone();
        m.values(&s.clone(), (0.0, 0.0)).into_iter().for_each(|v| s.set(v));
        s.opacity
    }
    #[test]
    fn transition_runs_and_reverses() {
        let (a, b) = (style(0.0), style(1.0));
        let mut m = Motion::default();
        let mut ev = vec![];
        m.restyle(&a, &a, &b, true, (0.0, 0.0));
        assert_eq!(opacity(&m, &b), 0.0);
        m.advance(0.25, &mut ev);
        assert!((opacity(&m, &b) - 0.25).abs() < 1e-6);
        // Назад идёт четверть времени.
        m.restyle(&b, &style(0.25), &a, true, (0.0, 0.0));
        m.advance(0.125, &mut ev);
        assert!((opacity(&m, &a) - 0.125).abs() < 1e-6);
        m.advance(0.13, &mut ev);
        assert_eq!((ev.len(), ev[0].0, &*ev[0].1), (1, MotionEvent::TransitionEnd, "opacity"));
        assert!((ev[0].2 - 0.25).abs() < 1e-6 && m.is_empty());
    }
    #[test]
    fn no_transition_for_same_or_discrete() {
        let mut m = Motion::default();
        let a = style(1.0);
        let mut b = a.clone();
        b.display = crate::style::Display::Block;
        m.restyle(&a, &a, &b, true, (0.0, 0.0));
        assert!(m.is_empty());
        b.background_color = Color::Rgba(Rgba::BLACK);
        m.restyle(&a, &a, &b, false, (0.0, 0.0));
        assert!(m.is_empty());
        m.restyle(&a, &a, &b, true, (0.0, 0.0));
        assert!(!m.is_empty());
    }
}

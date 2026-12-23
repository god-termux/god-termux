//! Кривые времени переходов и анимаций.
use crate::token::{Tok, S};
use crate::value::{mix, number};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jump {
    Start,
    End,
    None,
    Both,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Easing {
    Bezier(f32, f32, f32, f32),
    Steps(u32, Jump),
    /// Точки `linear()`: вход и выход.
    Points(Arc<Vec<(f32, f32)>>),
    Linear,
}

impl Easing {
    pub const EASE: Easing = Easing::Bezier(0.25, 0.1, 0.25, 1.0);

    pub fn parse(s: &mut S) -> Option<Easing> {
        for (w, e) in [
            ("linear", Easing::Linear),
            ("ease", Easing::EASE),
            ("ease-in", Easing::Bezier(0.42, 0.0, 1.0, 1.0)),
            ("ease-out", Easing::Bezier(0.0, 0.0, 0.58, 1.0)),
            ("ease-in-out", Easing::Bezier(0.42, 0.0, 0.58, 1.0)),
            ("step-start", Easing::Steps(1, Jump::Start)),
            ("step-end", Easing::Steps(1, Jump::End)),
        ] {
            if s.word(w) {
                return Some(e);
            }
        }
        let (name, a) = s.any_func()?;
        let mut parts = a.commas();
        match &**name {
            "cubic-bezier" => {
                let v: Vec<f32> = parts.iter_mut().map(|p| number(p).filter(|_| p.done())).collect::<Option<_>>()?;
                let [a, b, c, d] = v[..] else { return None };
                ((0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&c)).then_some(Easing::Bezier(a, b, c, d))
            }
            "steps" => {
                let n = number(parts.first_mut()?).filter(|n| n.fract() == 0.0 && *n >= 1.0)? as u32;
                let jump = match parts.get_mut(1) {
                    None => Jump::End,
                    Some(p) => match &*p.ident()?.to_ascii_lowercase() {
                        "start" | "jump-start" => Jump::Start,
                        "end" | "jump-end" => Jump::End,
                        "jump-none" if n >= 2 => Jump::None,
                        "jump-both" => Jump::Both,
                        _ => return None,
                    },
                };
                (parts.len() <= 2).then_some(Easing::Steps(n, jump))
            }
            "linear" => {
                let mut pts: Vec<(Option<f32>, f32)> = Vec::new();
                for p in &mut parts {
                    let (mut out, mut at) = (None, Vec::new());
                    while !p.done() {
                        match p.peek()? {
                            Tok::Pct(v) => {
                                p.next();
                                at.push(v / 100.0);
                            }
                            _ if out.is_none() => out = Some(number(p)?),
                            _ => return None,
                        }
                    }
                    let out = out?;
                    match at[..] {
                        [] => pts.push((None, out)),
                        [a] => pts.push((Some(a), out)),
                        [a, b] => pts.extend([(Some(a), out), (Some(b), out)]),
                        _ => return None,
                    }
                }
                if pts.len() < 2 {
                    return None;
                }
                Some(Easing::Points(spread(pts, 1.0).into()))
            }
            _ => None,
        }
    }

    /// Выход для входа от 0 до 1. `before` верно до начала активной фазы.
    pub fn at(&self, x: f32, before: bool) -> f32 {
        match self {
            Easing::Linear => x,
            Easing::Bezier(x1, y1, x2, y2) => bezier(*x1, *y1, *x2, *y2, x),
            Easing::Steps(n, jump) => {
                let n = *n as f32;
                let mut step = (x * n).floor();
                if matches!(jump, Jump::Start | Jump::Both) {
                    step += 1.0;
                }
                if before && (x * n).fract() == 0.0 {
                    step -= 1.0;
                }
                let jumps = match jump {
                    Jump::None => n - 1.0,
                    Jump::Both => n + 1.0,
                    _ => n,
                };
                let step = if x >= 0.0 { step.max(0.0) } else { step };
                (if x <= 1.0 { step.min(jumps) } else { step }) / jumps
            }
            Easing::Points(p) => {
                let i = p.iter().rposition(|q| q.0 <= x).unwrap_or(0).min(p.len() - 2);
                let (a, b) = (p[i], p[i + 1]);
                if a.0 == b.0 {
                    return b.1;
                }
                mix(a.1, b.1, (x - a.0) / (b.0 - a.0))
            }
        }
    }
}

/// Расставляет пропущенные места равномерно и не даёт им убывать.
pub fn spread(pts: Vec<(Option<f32>, f32)>, end: f32) -> Vec<(f32, f32)> {
    let mut at: Vec<Option<f32>> = pts.iter().map(|p| p.0).collect();
    let n = at.len();
    if let Some(f) = at.first_mut() {
        f.get_or_insert(0.0);
    }
    if let Some(l) = at.last_mut() {
        l.get_or_insert(end);
    }
    let mut high = f32::NEG_INFINITY;
    for a in at.iter_mut().flatten() {
        *a = a.max(high);
        high = *a;
    }
    let mut i = 0;
    while i < n {
        if at[i].is_none() {
            let j = (i..n).find(|j| at[*j].is_some()).unwrap_or(n - 1);
            let (a, b) = (at[i - 1].unwrap_or(0.0), at[j].unwrap_or(end));
            let gap = (j - i + 1) as f32;
            for (k, slot) in at[i..j].iter_mut().enumerate() {
                *slot = Some(mix(a, b, (k + 1) as f32 / gap));
            }
            i = j;
        }
        i += 1;
    }
    at.into_iter().zip(pts).map(|(a, p)| (a.unwrap_or(0.0), p.1)).collect()
}

fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let (x1, y1, x2, y2, x) = (x1 as f64, y1 as f64, x2 as f64, y2 as f64, x as f64);
    if x <= 0.0 || x >= 1.0 {
        // За концами кривая идёт по касательной, здесь это сами концы.
        return x.clamp(0.0, 1.0) as f32;
    }
    let f = |a: f64, b: f64, t: f64| ((1.0 - 3.0 * b + 3.0 * a) * t + (3.0 * b - 6.0 * a)) * t * t + 3.0 * a * t;
    let (mut lo, mut hi, mut t) = (0.0, 1.0, x);
    for _ in 0..40 {
        let v = f(x1, x2, t);
        if (v - x).abs() < 1e-7 {
            break;
        }
        if v < x {
            lo = t;
        } else {
            hi = t;
        }
        t = (lo + hi) / 2.0;
    }
    f(y1, y2, t) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::tokenize;
    fn e(s: &str) -> Option<Easing> {
        let t: Vec<Tok> = tokenize(s).into_iter().map(|t| t.tok).filter(|t| *t != Tok::Ws).collect();
        Easing::parse(&mut S::new(&t, ""))
    }
    #[test]
    fn curves() {
        assert!((Easing::EASE.at(0.5, false) - 0.8024).abs() < 1e-3);
        assert_eq!(e("steps(4)").unwrap().at(0.5, false), 0.5);
        assert_eq!(e("steps(8, jump-none)").unwrap().at(1.0, false), 1.0);
        assert_eq!(e("steps(2, start)").unwrap().at(0.0, false), 0.5);
        assert_eq!(e("linear(0, 0.5 20%, 1)").unwrap().at(0.1, false), 0.25);
        assert!(e("cubic-bezier(2, 0, 0, 0)").is_none());
        assert!(e("steps(0)").is_none());
        assert_eq!(spread(vec![(None, 0.0), (None, 1.0), (None, 2.0)], 1.0)[1].0, 0.5);
    }
}

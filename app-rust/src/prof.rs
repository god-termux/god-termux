//! Лёгкий профайлер: именованные замеры `scope("имя")` и плавающая панель с таблицей.
//! Выключен — каждый замер стоит одно чтение атомика. Включён — `Instant::now` и короткая блокировка.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, ClickEvent, FontWeight, Pixels, Window, App};

static ENABLED: AtomicBool = AtomicBool::new(false);
static REG: Mutex<Option<Reg>> = Mutex::new(None);

#[derive(Clone, Copy, Default, Debug)]
struct Acc {
    cnt: u32,
    total_us: u64,
    max_us: u32,
}

struct Entry {
    name: &'static str,
    cur: Acc,
    shown: Acc,
    all_max_us: u32,
    last_us: u32,
}

struct Reg {
    entries: Vec<Entry>,
    window_start: Instant,
    shown_span: f32,
}

/// Строка таблицы за последнюю полную секунду.
#[derive(Clone, Debug)]
pub struct Row {
    pub name: &'static str,
    pub per_sec: f32,
    pub avg_ms: f32,
    pub max_ms: f32,
    pub all_max_ms: f32,
    pub total_ms_per_sec: f32,
}

/// Диагностика: значение из `~/.termux/gpui-gfx.conf` (строки `ключ=значение`).
pub fn conf(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(std::path::Path::new(crate::paths::paths().config.as_str()).join("gpui-gfx.conf")).ok()?;
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().to_string())
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn reset() {
    if let Ok(mut g) = REG.lock() {
        *g = None;
    }
}

/// Охранник замера: время считается до `drop`.
pub struct Scope {
    name: &'static str,
    t0: Option<Instant>,
}

#[inline]
pub fn scope(name: &'static str) -> Scope {
    Scope {
        name,
        t0: if ENABLED.load(Ordering::Relaxed) { Some(Instant::now()) } else { None },
    }
}

impl Drop for Scope {
    #[inline]
    fn drop(&mut self) {
        if let Some(t0) = self.t0 {
            record(self.name, t0.elapsed());
        }
    }
}

/// Добавляет готовый замер (для накопления внутри цикла).
pub fn record(name: &'static str, d: Duration) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let us = d.as_micros().min(u32::MAX as u128) as u32;
    let Ok(mut g) = REG.lock() else { return };
    let reg = g.get_or_insert_with(|| Reg { entries: Vec::new(), window_start: Instant::now(), shown_span: 1.0 });
    let e = match reg.entries.iter().position(|e| e.name == name) {
        Some(i) => &mut reg.entries[i],
        None => {
            reg.entries.push(Entry { name, cur: Acc::default(), shown: Acc::default(), all_max_us: 0, last_us: 0 });
            reg.entries.last_mut().unwrap()
        }
    };
    e.cur.cnt += 1;
    e.cur.total_us += us as u64;
    e.cur.max_us = e.cur.max_us.max(us);
    e.all_max_us = e.all_max_us.max(us);
    e.last_us = us;
}

/// Показатели за последнюю полную секунду; сверху замеры с самым большим пиком за всё время.
pub fn snapshot() -> Vec<Row> {
    let Ok(mut g) = REG.lock() else { return Vec::new() };
    let Some(reg) = g.as_mut() else { return Vec::new() };
    let span = reg.window_start.elapsed().as_secs_f32();
    if span >= 1.0 {
        for e in &mut reg.entries {
            e.shown = e.cur;
            e.cur = Acc::default();
        }
        reg.shown_span = span;
        reg.window_start = Instant::now();
    }
    let span = reg.shown_span.max(0.1);
    let mut rows: Vec<Row> = reg
        .entries
        .iter()
        .filter(|e| e.shown.cnt > 0)
        .map(|e| Row {
            name: e.name,
            per_sec: e.shown.cnt as f32 / span,
            avg_ms: e.shown.total_us as f32 / e.shown.cnt as f32 / 1000.0,
            max_ms: e.shown.max_us as f32 / 1000.0,
            all_max_ms: e.all_max_us as f32 / 1000.0,
            total_ms_per_sec: e.shown.total_us as f32 / 1000.0 / span,
        })
        .collect();
    rows.sort_by(|a, b| b.all_max_ms.total_cmp(&a.all_max_ms));
    rows
}

/// Форматирует строку таблицы моноширинными колонками.
pub fn format_row(r: &Row) -> String {
    format!(
        "{:<17}{:>6.1}{:>7.2}{:>7.1}{:>7.1}",
        r.name.chars().take(17).collect::<String>(),
        r.per_sec,
        r.avg_ms,
        r.max_ms,
        r.all_max_ms
    )
}

#[derive(Clone, Debug)]
pub enum ProfCmd {
    Reset,
    TogglePause,
    Collapse,
    Expand,
    ToggleSync,
    Close,
}

pub type ProfSink = std::rc::Rc<dyn Fn(ProfCmd, &mut Window, &mut App)>;

/// Плавающая панель: не перекрывает остальной экран, чтобы лаги можно было ловить в работе.
pub fn render_panel(
    rows: &[Row],
    summary: &str,
    paused: bool,
    collapsed: bool,
    sync: bool,
    safe_top: Pixels,
    on: ProfSink,
) -> AnyElement {
    let _p = scope("ui.profiler");
    if collapsed {
        // Плашка: замеры идут, окно не мешает открыть лагающее меню.
        let fps = rows.iter().find(|r| r.name == "gpui.frame(всё)").map(|r| r.per_sec).unwrap_or(0.0);
        let worst = rows.iter().find(|r| r.name == "gpui.frame(всё)").map(|r| r.max_ms).unwrap_or(0.0);
        let fps_color = if fps >= 50.0 { 0x80f4d0 } else if fps >= 30.0 { 0xf4d080 } else { 0xf48080 };
        let on2 = on.clone();
        return div()
            .absolute()
            .top(safe_top + px(30.0))
            .right(px(6.0))
            .child(
                div()
                    .id("prof-chip")
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded_full()
                    .bg(rgba(0x0b0c0fe6))
                    .border_1()
                    .border_color(rgba(0x80f4d066))
                    .text_size(px(11.0))
                    .font_family("Droid Sans Mono")
                    .text_color(rgb(fps_color))
                    .active(|s| s.opacity(0.6))
                    .on_click(move |_: &ClickEvent, w, cx| on2(ProfCmd::Expand, w, cx))
                    .child(format!("{:.0} FPS · макс {:.0} мс", fps, worst)),
            )
            .into_any_element();
    }
    let btn = |id: &'static str, text: &str, cmd: ProfCmd| {
        let on = on.clone();
        div()
            .id(id)
            .px(px(10.0))
            .py(px(4.0))
            .rounded(px(8.0))
            .bg(rgba(0xffffff22))
            .text_size(px(11.0))
            .text_color(rgb(0xffffff))
            .active(|s| s.opacity(0.6))
            .on_click(move |_: &ClickEvent, w, cx| on(cmd.clone(), w, cx))
            .child(text.to_string())
    };
    let header = format!("{:<17}{:>6}{:>7}{:>7}{:>7}", "замер (по пику)", "/с", "ср,мс", "макс1с", "ПИК");
    let mut table = div()
        .id("prof-scroll")
        .max_h(px(300.0))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .font_family("Droid Sans Mono")
        .text_size(px(10.0))
        .child(div().text_color(rgb(0x9aa0aa)).child(header));
    for r in rows.iter().take(40) {
        let hot = r.max_ms > 16.0;
        table = table.child(
            div()
                .text_color(if hot { rgb(0xffc266) } else { rgb(0xedeef0) })
                .child(format_row(r)),
        );
    }
    if rows.is_empty() {
        table = table.child(div().text_color(rgb(0x9aa0aa)).child("ждём данные…"));
    }
    div()
        .absolute()
        .top(safe_top + px(30.0))
        .left(px(6.0))
        .right(px(6.0))
        .child(
            div()
                .w_full()
                .p(px(8.0))
                .rounded(px(12.0))
                .bg(rgba(0x0b0c0fe6))
                .border_1()
                .border_color(rgba(0xffffff33))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(0x80f4d0))
                                .child(summary.to_string()),
                        )
                        .child(btn("prof-pause", if paused { "Пуск" } else { "Пауза" }, ProfCmd::TogglePause))
                        .child(btn("prof-reset", "Сброс", ProfCmd::Reset))
                        .child(btn("prof-sync", if sync { "GPU-синхр: вкл" } else { "GPU-синхр" }, ProfCmd::ToggleSync))
                        .child(btn("prof-collapse", "Свернуть", ProfCmd::Collapse))
                        .child(btn("prof-close", "×", ProfCmd::Close)),
                )
                .child(table),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn records_only_when_enabled_and_sorts_by_total() {
        reset();
        set_enabled(false);
        record("off", Duration::from_millis(5));
        assert!(snapshot().is_empty());
        set_enabled(true);
        record("small", Duration::from_micros(100));
        for _ in 0..3 {
            record("big", Duration::from_millis(4));
        }
        std::thread::sleep(Duration::from_millis(1050));
        // Параллельные тесты тоже пишут замеры (vt.feed и т.п.): смотрим только свои имена.
        let rows: Vec<Row> = snapshot().into_iter().filter(|r| r.name == "big" || r.name == "small").collect();
        set_enabled(false);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "big");
        assert!((rows[0].avg_ms - 4.0).abs() < 0.1);
        assert!((rows[0].max_ms - 4.0).abs() < 0.1);
        assert!(format_row(&rows[0]).starts_with("big"));
        reset();
    }
}

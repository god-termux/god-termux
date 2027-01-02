//! Экран сеанса для браузера: строки с уже посчитанными цветами.
use crate::{
    config::{ColorPalette, CursorStyle},
    renderer::resolve_cell_colors,
    session::Session,
};
use serde_json::json;
use std::fmt::Write;
use vt100::MouseProtocolMode;

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const UNDERLINE: u8 = 4;
const DIM: u8 = 8;
/// Знак на две клетки.
const WIDE: u8 = 16;
/// Знак, который запасной шрифт браузера может нарисовать другой ширины.
const ALONE: u8 = 32;

/// То, что видно на экране, по строкам. Каждая строка — готовый JSON, по нему видно, изменилась ли она.
#[derive(Default, PartialEq)]
pub struct Grid {
    pub session: u64,
    pub size: (u16, u16),
    pub lines: Vec<String>,
    /// Курсор, прокрутка, подсказка и режим мыши.
    pub rest: String,
}

/// Показывает сеанс, отмотанный на `offset` строк назад, и возвращает всё на место:
/// у телефона и у каждой страницы своя прокрутка.
pub fn at<T>(s: &mut Session, offset: usize, read: impl FnOnce(&mut Session) -> T) -> T {
    let saved = s.parser.screen().scrollback();
    s.parser.screen_mut().set_scrollback(offset);
    let out = read(s);
    s.parser.screen_mut().set_scrollback(saved);
    out
}

/// Есть ли такой знак в любом моноширинном шрифте.
fn common(c: char) -> bool {
    matches!(c, ' '..='\u{24f}' | '\u{370}'..='\u{52f}' | '\u{2500}'..='\u{259f}')
}

fn line(s: &Session, row: u16, palette: &ColorPalette, typed: &[((u16, u16), u32)]) -> String {
    let screen = s.parser.screen();
    let cols = screen.size().1;
    let plain = (palette.fg, palette.bg, 0u8);
    // Знаки и их вид.
    let mut spans: Vec<(String, (u32, u32, u8))> = Vec::new();
    for col in 0..cols {
        let Some(cell) = screen.cell(row, col).filter(|c| !c.is_wide_continuation()) else { continue };
        let (mut fg, bg) = resolve_cell_colors(cell, palette, false, false);
        if let Ok(i) = typed.binary_search_by_key(&(row, col), |t| t.0) {
            fg = typed[i].1;
        }
        let text = if cell.has_contents() { cell.contents() } else { " " };
        let mut flags = 0;
        for (on, flag) in [
            (cell.bold(), BOLD),
            (cell.italic(), ITALIC),
            (cell.underline(), UNDERLINE),
            (cell.dim(), DIM),
            (cell.is_wide(), WIDE),
            (!cell.is_wide() && !text.chars().all(common), ALONE),
        ] {
            if on {
                flags |= flag;
            }
        }
        // Пробелу цвет букв не важен, так соседние куски чаще сливаются.
        if text == " " && flags & UNDERLINE == 0 {
            (fg, flags) = (palette.fg, 0);
        }
        match spans.last_mut() {
            Some((all, look)) if *look == (fg, bg, flags) && flags & (WIDE | ALONE) == 0 => all.push_str(text),
            _ => spans.push((text.into(), (fg, bg, flags))),
        }
    }
    if let Some((text, look)) = spans.last_mut() {
        if *look == plain {
            text.truncate(text.trim_end_matches(' ').len());
        }
        if text.is_empty() {
            spans.pop();
        }
    }
    let mut out = format!("[{}", u8::from(screen.row_wrapped(row)));
    for (text, (fg, bg, flags)) in spans {
        let color = |c: u32, default: u32| if c == default { -1 } else { i64::from(c) };
        let text = serde_json::Value::from(text);
        _ = write!(out, ",[{text},{},{},{flags}]", color(fg, palette.fg), color(bg, palette.bg));
    }
    out + "]"
}

pub fn read(s: &mut Session, offset: usize, palette: &ColorPalette, cursor: CursorStyle) -> Grid {
    let history = s.scrollback_metrics().1;
    let offset = offset.min(history);
    let live = offset == 0;
    at(s, offset, |s| {
        let size = s.parser.screen().size();
        let typed = if live { s.input_colours() } else { Vec::new() };
        let hint = if live { s.suggestion() } else { None };
        let screen = s.parser.screen();
        let (row, col) = screen.cursor_position();
        let rest = json!({
            "offset": offset,
            "history": history,
            "cursor": (live && !screen.hide_cursor()).then_some((row, col)),
            "shape": match s.effective_cursor_style(cursor) { CursorStyle::Block => "block", CursorStyle::Underline => "line", CursorStyle::Bar => "bar" },
            "hint": hint.map(|(_, rest)| rest),
            // 0 — мышь программе не нужна, 1 — нажатия, 2 — ещё и перетаскивание, 3 — любые движения.
            "mouse": match screen.mouse_protocol_mode() {
                MouseProtocolMode::None => 0,
                MouseProtocolMode::ButtonMotion => 2,
                MouseProtocolMode::AnyMotion => 3,
                _ => 1,
            },
            "full": screen.alternate_screen(),
            "title": s.osc_title(),
        });
        Grid {
            session: s.id,
            size,
            lines: (0..size.0).map(|row| line(s, row, palette, &typed)).collect(),
            rest: rest.to_string(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        let mut s = Session::new(1, 3, 20, 100);
        s.feed(text.as_bytes());
        read(&mut s, 0, &ColorPalette::default_dark(), CursorStyle::Block).lines
    }

    #[test]
    fn colours_and_styles_make_separate_pieces() {
        let red = ColorPalette::default_dark().ansi[1];
        let [first, second, third] = &lines("a\x1b[31mb\x1b[0;1;4mc\x1b[0m d\r\n\x1b[41m  \x1b[0m  \r\n\"<\\")[..] else { panic!() };
        assert_eq!(*first, format!(r#"[0,["a",-1,-1,0],["b",{red},-1,0],["c",-1,-1,5],[" d",-1,-1,0]]"#));
        assert_eq!(*second, format!(r#"[0,["  ",-1,{red},0]]"#));
        assert_eq!(*third, r#"[0,["\"<\\",-1,-1,0]]"#);
    }

    #[test]
    fn wide_and_rare_characters_keep_their_cells() {
        assert_eq!(lines("я世─✓✓")[0], r#"[0,["я",-1,-1,0],["世",-1,-1,16],["─",-1,-1,0],["✓",-1,-1,32],["✓",-1,-1,32]]"#);
    }

    #[test]
    fn a_long_line_is_marked_as_one() {
        let all = lines(&"x".repeat(25));
        assert!(all[0].starts_with("[1,") && all[1].starts_with("[0,"));
        assert_eq!(all[2], "[0]");
    }

    #[test]
    fn looking_back_does_not_move_the_phone() {
        let mut s = Session::new(1, 3, 20, 100);
        s.feed((0..20).map(|i| format!("{i}\r\n")).collect::<String>().as_bytes());
        s.parser.screen_mut().set_scrollback(2);
        let palette = ColorPalette::default_dark();
        let grid = read(&mut s, 5, &palette, CursorStyle::Block);
        assert_eq!(s.parser.screen().scrollback(), 2);
        assert_eq!(grid.lines[0], r#"[0,["13",-1,-1,0]]"#);
        assert!(grid.rest.contains(r#""cursor":null"#) && grid.rest.contains(r#""history":18"#), "{}", grid.rest);
        // Дальше начала истории отмотать нельзя.
        assert!(read(&mut s, 999, &palette, CursorStyle::Block).lines[0].contains(r#""0""#));
    }
}

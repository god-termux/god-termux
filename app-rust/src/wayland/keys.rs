//! Экранные клавиши, макросы и клавиатура телефона дают байты терминала.
//! Окнам нужны нажатия клавиш, поэтому байты переводятся обратно.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Код клавиши из `linux/input-event-codes.h`.
    Code(u32),
    /// Символ; клавиша и раскладка для него ищутся в таблице клавиатуры.
    Char(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub key: Key,
    pub mods: Mods,
}

/// Нажатие или отпускание на настоящей клавиатуре.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Press {
    /// Код клавиши от ядра.
    pub scan: u32,
    /// Символ в раскладке, выбранной в Android, без Ctrl, Alt и Caps Lock.
    pub ch: Option<char>,
    pub down: bool,
    pub caps: bool,
    pub num: bool,
}

/// Клавиши, которые достаются окну. Громкость, питание и медиа остаются Android.
pub fn for_window(scan: u32) -> bool {
    matches!(scan, 1..=111 | 117 | 119 | 121..=127 | 183..=194)
}

pub fn is_modifier(scan: u32) -> bool {
    matches!(scan, 29 | 42 | 54 | 56 | 97 | 100 | 125 | 126)
}

/// Caps Lock, Num Lock, Scroll Lock.
pub fn is_lock(scan: u32) -> bool {
    matches!(scan, 58 | 69 | 70)
}

pub fn is_keypad(scan: u32) -> bool {
    matches!(scan, 55 | 71..=83 | 96 | 98)
}

pub const ESC: u32 = 1;
const BACKSPACE: u32 = 14;
const TAB: u32 = 15;
const ENTER: u32 = 28;
const F: [u32; 12] = [59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88];

fn function_key(params: &[u32], last: u8) -> Option<u32> {
    Some(match last {
        b'A' => 103,
        b'B' => 108,
        b'C' => 106,
        b'D' => 105,
        b'H' => 102,
        b'F' => 107,
        b'P'..=b'S' => F[usize::from(last - b'P')],
        b'Z' => TAB,
        b'~' => match *params.first()? {
            1 | 7 => 102,
            2 => 110,
            3 => 111,
            4 | 8 => 107,
            5 => 104,
            6 => 109,
            n @ 11..=15 => F[n as usize - 11],
            n @ 17..=21 => F[n as usize - 12],
            n @ 23..=24 => F[n as usize - 13],
            _ => return None,
        },
        _ => return None,
    })
}

/// Разбирает `ESC [ … X` и `ESC O X` после `ESC`. Возвращает клавишу и длину.
fn escape(bytes: &[u8]) -> Option<(Option<Stroke>, usize)> {
    if !matches!(bytes.first()?, b'[' | b'O') {
        return None;
    }
    let end = 1 + bytes[1..].iter().position(|b| (0x40..=0x7e).contains(b))?;
    let params: Vec<u32> = std::str::from_utf8(&bytes[1..end])
        .ok()?
        .split(';')
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let bits = params.get(1).map_or(0, |m| m.saturating_sub(1));
    let mods = Mods { shift: bits & 1 != 0 || bytes[end] == b'Z', alt: bits & 2 != 0, ctrl: bits & 4 != 0 };
    let key = function_key(&params, bytes[end]).map(|code| Stroke { key: Key::Code(code), mods });
    Some((key, end + 1))
}

/// Переводит ввод терминала в нажатия клавиш.
pub fn decode(bytes: &[u8]) -> Vec<Stroke> {
    let mut out = Vec::new();
    let (mut i, mut alt) = (0, false);
    while i < bytes.len() {
        let (mut key, mut ctrl, mut len) = (None, false, 1);
        match bytes[i] {
            0x1b => {
                if let Some((stroke, used)) = escape(&bytes[i + 1..]) {
                    out.extend(stroke.map(|mut s| {
                        s.mods.alt |= alt;
                        s
                    }));
                    (i, alt) = (i + 1 + used, false);
                    continue;
                }
                // `ESC x` — это Alt+x, а одиночный `ESC` — сама клавиша.
                if !alt && bytes.get(i + 1).is_some_and(|&b| b != 0x1b) {
                    (i, alt) = (i + 1, true);
                    continue;
                }
                key = Some(Key::Code(ESC));
            }
            b'\r' | b'\n' => key = Some(Key::Code(ENTER)),
            b'\t' => key = Some(Key::Code(TAB)),
            0x7f | 0x08 => key = Some(Key::Code(BACKSPACE)),
            0 => (key, ctrl) = (Some(Key::Char(' ')), true),
            b @ 1..=26 => (key, ctrl) = (Some(Key::Char((b + b'a' - 1) as char)), true),
            b @ 0x1c..=0x1f => (key, ctrl) = (Some(Key::Char((b + 0x40) as char)), true),
            _ => {
                let tail = &bytes[i..bytes.len().min(i + 4)];
                let text = match std::str::from_utf8(tail) {
                    Ok(text) => text,
                    Err(e) => std::str::from_utf8(&tail[..e.valid_up_to()]).unwrap_or_default(),
                };
                if let Some(ch) = text.chars().next() {
                    (key, len) = (Some(Key::Char(ch)), ch.len_utf8());
                }
            }
        }
        out.extend(key.map(|key| Stroke { key, mods: Mods { ctrl, alt, shift: false } }));
        (i, alt) = (i + len, false);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_bytes_become_keys() {
        let show = |bytes: &[u8]| {
            decode(bytes)
                .iter()
                .map(|s| {
                    let m = [(s.mods.ctrl, "C-"), (s.mods.alt, "A-"), (s.mods.shift, "S-")];
                    let m: String = m.iter().filter(|m| m.0).map(|m| m.1).collect();
                    match s.key {
                        Key::Code(c) => format!("{m}{c}"),
                        Key::Char(c) => format!("{m}'{c}'"),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        for (bytes, want) in [
            (&b"aZ"[..], "'a' 'Z'"),
            ("ёї€😀".as_bytes(), "'ё' 'ї' '€' '😀'"),
            (b"\r\t\x7f", "28 15 14"),
            (b"\x03\x1a", "C-'c' C-'z'"),
            (b"\x1b", "1"),
            (b"\x1b\x1b", "1 1"),
            (b"\x1bx", "A-'x'"),
            (b"\x1b[A\x1bOB", "103 108"),
            (b"\x1b[1;5C\x1b[1;4D", "C-106 A-S-105"),
            (b"\x1b[3~\x1b[5~\x1b[24~\x1bOP\x1b[15~\x1b[17~", "111 104 88 59 63 64"),
            (b"\x1b[Z", "S-15"),
            (b"\x1b[999~a", "'a'"),
            (b"\xff\xfea", "'a'"),
        ] {
            assert_eq!(show(bytes), want, "{bytes:?}");
        }
    }
}

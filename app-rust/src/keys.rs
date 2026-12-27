//! Клавиши настоящей клавиатуры и системная «Назад»: что берёт терминал, а что остаётся Android.
use std::collections::HashSet;

pub const DOWN: i32 = 0;
const UP: i32 = 1;

pub const BACK: i32 = 4;
pub const ENTER: i32 = 66;
pub const BACKSPACE: i32 = 67;
pub const FORWARD_DELETE: i32 = 112;
pub const NUMPAD_ENTER: i32 = 160;

#[derive(Clone, Copy, Default)]
pub struct Key {
    pub code: i32,
    pub action: i32,
    pub repeat: i32,
    pub cancelled: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Символ без учёта Ctrl и Alt.
    pub unicode: i32,
    /// Код от ядра, есть только у настоящей клавиатуры.
    pub scan: u32,
    pub caps: bool,
    pub num: bool,
}

impl Key {
    /// Символ клавиши. Отрицательный код — знак ударения, который ждёт букву.
    pub fn typed(&self) -> Option<char> {
        u32::try_from(self.unicode).ok().and_then(char::from_u32).filter(|c| *c != '\0')
    }
}

fn is_modifier(code: i32) -> bool {
    // Alt, Shift, Ctrl, Caps Lock, Scroll Lock, Meta, Fn, Num Lock.
    matches!(code, 57..=60 | 113..=119 | 143)
}

fn is_volume(code: i32) -> bool {
    matches!(code, 24 | 25 | 164)
}

/// Середина крестовины, A и B на пульте.
fn is_button(code: i32) -> bool {
    matches!(code, 23 | 96 | 97)
}

/// Стрелки, кнопки, Tab, Page Up и Down, Escape, Delete, Home, End, Insert, F1–F12.
fn is_special(code: i32) -> bool {
    is_button(code) || matches!(code, 19..=22 | 61 | 92 | 93 | 111 | FORWARD_DELETE | 122..=124 | 131..=142)
}

/// Клавиши, нажатие которых забрал терминал: ему же достанется отпускание.
#[derive(Default)]
pub struct Held(HashSet<i32>);

impl Held {
    /// `send` передаёт нажатие терминалу и возвращает, пригодилось ли оно.
    /// `true` в ответе — Android эту клавишу не увидит.
    pub fn event(&mut self, key: Key, send: impl FnOnce(Key) -> bool) -> bool {
        if key.code == BACK {
            // Собственный ответ Android уничтожил бы окно. «Назад» срабатывает на отпускании.
            if key.action == DOWN {
                self.0.insert(BACK);
            } else if self.0.remove(&BACK) && !key.cancelled {
                send(Key { code: BACK, ..Key::default() });
            }
            return true;
        }
        let typing = key.typed().is_some() || matches!(key.code, ENTER | BACKSPACE | NUMPAD_ENTER);
        if is_volume(key.code) || is_modifier(key.code) || !(typing || is_special(key.code) || key.ctrl || key.alt) {
            return false;
        }
        match key.action {
            // Удержание кнопки нажимает её один раз.
            DOWN if key.repeat > 0 && is_button(key.code) => self.0.contains(&key.code),
            DOWN => {
                let used = send(key);
                if used {
                    self.0.insert(key.code);
                }
                used
            }
            UP => self.0.remove(&key.code),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(held: &mut Held, key: Key, used: bool) -> (bool, bool) {
        let mut sent = false;
        let ours = held.event(key, |_| {
            sent = true;
            used
        });
        (sent, ours)
    }

    fn key(code: i32) -> Key {
        Key { code, ..Key::default() }
    }

    #[test]
    fn only_special_keys_and_shortcuts_go_to_the_terminal() {
        let held = &mut Held::default();
        for code in [131, 142, 21, 23, 96, 97, 112, 111, 61, 92, 93, 122, 123, 124] {
            assert_eq!(press(held, key(code), true), (true, true), "{code}");
        }
        // Буквы, Enter и Backspace тоже: поле ввода Android получает их, только когда в нём пишут.
        for code in [66, 67, 160] {
            assert_eq!(press(held, key(code), true), (true, true), "{code}");
        }
        assert_eq!(press(held, Key { unicode: 'a' as i32, ..key(29) }, true), (true, true));
        // Ctrl, Shift, Alt, громкость, клавиша без символа, знак ударения.
        for code in [113, 60, 58, 24, 25, 164, 29] {
            assert_eq!(press(held, key(code), true), (false, false), "{code}");
        }
        assert_eq!(press(held, Key { unicode: i32::MIN | 0x301, ..key(29) }, true), (false, false));
        assert_eq!(press(held, Key { ctrl: true, ..key(29) }, true), (true, true));
        assert_eq!(press(held, Key { alt: true, ..key(29) }, true), (true, true));
        assert_eq!(press(held, Key { ctrl: true, ..key(113) }, true), (false, false));
    }

    #[test]
    fn release_follows_the_press() {
        let held = &mut Held::default();
        let up = Key { action: UP, ..key(19) };
        assert_eq!(press(held, up, true), (false, false));
        assert_eq!(press(held, key(19), true), (true, true));
        assert_eq!(press(held, up, true), (false, true));
        assert_eq!(press(held, key(19), false), (true, false));
        assert_eq!(press(held, up, true), (false, false));
    }

    #[test]
    fn holding_repeats_arrows_but_not_buttons() {
        let held = &mut Held::default();
        for (code, repeats) in [(19, true), (23, false)] {
            press(held, key(code), true);
            assert_eq!(press(held, Key { repeat: 1, ..key(code) }, true), (repeats, true));
        }
    }

    #[test]
    fn back_works_on_release_and_never_reaches_android() {
        let held = &mut Held::default();
        let up = Key { action: UP, ..key(BACK) };
        assert_eq!(press(held, up, true), (false, true), "нажатие было в другом окне");
        assert_eq!(press(held, key(BACK), true), (false, true));
        assert_eq!(press(held, up, false), (true, true));
        press(held, key(BACK), true);
        assert_eq!(press(held, Key { cancelled: true, ..up }, true), (false, true));
    }
}

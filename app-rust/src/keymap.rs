//! Кодирование нажатий клавиш, модификаторов и текстового ввода в ANSI-последовательности Termux.

/// Состояние клавиши-модификатора (CTRL, ALT, SHIFT, FN).
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum ModState {
    #[default]
    Off,
    OneShot,
    Locked,
}

impl ModState {
    /// Активен ли модификатор (OneShot или Locked).
    pub fn is_active(self) -> bool {
        !matches!(self, Self::Off)
    }

    /// Зафиксирован ли модификатор двойным тапом / удержанием.
    pub fn is_locked(self) -> bool {
        matches!(self, Self::Locked)
    }

    /// Обрабатывает нажатие по модификатору:
    /// 1 тап `Off -> OneShot`, второй тап в пределах `320 мс` `OneShot -> Locked`, иначе `-> Off`.
    pub fn on_tap(&mut self, now_ms: u64, last_tap_ms: &mut u64) {
        match *self {
            Self::Off => {
                *self = Self::OneShot;
                *last_tap_ms = now_ms;
            }
            Self::OneShot => {
                if now_ms >= *last_tap_ms && now_ms - *last_tap_ms <= 320 {
                    *self = Self::Locked;
                } else {
                    *self = Self::Off;
                }
                *last_tap_ms = 0;
            }
            Self::Locked => {
                *self = Self::Off;
                *last_tap_ms = 0;
            }
        }
    }

    /// Сбрасывает одноразовый модификатор в `Off`, не затрагивая `Locked`.
    pub fn consume_oneshot(&mut self) {
        if *self == Self::OneShot {
            *self = Self::Off;
        }
    }
}

/// Набор всех экранных/виртуальных модификаторов.
#[derive(Clone, Copy, Default, Debug)]
pub struct ModifiersState {
    pub ctrl: ModState,
    pub alt: ModState,
    pub shift: ModState,
    pub fn_mod: ModState,
}

impl ModifiersState {
    /// Возвращает `true`, если активен хотя бы один модификатор.
    pub fn any_active(&self) -> bool {
        self.ctrl.is_active()
            || self.alt.is_active()
            || self.shift.is_active()
            || self.fn_mod.is_active()
    }

    /// Сбрасывает все одноразовые (`OneShot`) модификаторы.
    pub fn consume_oneshots(&mut self) {
        self.ctrl.consume_oneshot();
        self.alt.consume_oneshot();
        self.shift.consume_oneshot();
        self.fn_mod.consume_oneshot();
    }
}

/// Результат кодирования нажатия клавиши или ввода текста.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyOutput {
    Bytes(Vec<u8>),
    ToggleKeyboard,
    ToggleDrawer,
    Paste,
    ToggleToolbar,
    Noop,
}

/// Кодирует именованную клавишу (`ESC`, `UP`, `F1..F12`, `KEYBOARD`, ...) с учётом активных модификаторов.
pub fn encode_named_key(
    key_name: &str,
    mods: &mut ModifiersState,
    app_cursor: bool,
) -> KeyOutput {
    let canonical = canonical_key_name(key_name);
    match canonical {
        "CTRL" | "ALT" | "SHIFT" | "FN" => return KeyOutput::Noop,
        "KEYBOARD" => {
            mods.consume_oneshots();
            return KeyOutput::ToggleKeyboard;
        }
        "DRAWER" => {
            mods.consume_oneshots();
            return KeyOutput::ToggleDrawer;
        }
        "PASTE" => {
            mods.consume_oneshots();
            return KeyOutput::Paste;
        }
        "SCROLL" => {
            mods.consume_oneshots();
            return KeyOutput::Noop;
        }
        _ => {}
    }

    let csi_mod = csi_modifier(mods);
    let bytes = match canonical {
        "ESC" => b"\x1b".to_vec(),
        "TAB" => {
            if mods.shift.is_active() {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
        "ENTER" => {
            if mods.alt.is_active() {
                b"\x1b\r".to_vec()
            } else {
                b"\r".to_vec()
            }
        }
        "BKSP" => {
            let mut out = Vec::with_capacity(2);
            if mods.alt.is_active() {
                out.push(0x1b);
            }
            out.push(if mods.ctrl.is_active() { 0x08 } else { 0x7f });
            out
        }
        "SPACE" => {
            let mut out = Vec::with_capacity(2);
            if mods.alt.is_active() {
                out.push(0x1b);
            }
            out.push(if mods.ctrl.is_active() { 0x00 } else { b' ' });
            out
        }
        "UP" => encode_cursor_or_ss3('A', csi_mod, app_cursor),
        "DOWN" => encode_cursor_or_ss3('B', csi_mod, app_cursor),
        "RIGHT" => encode_cursor_or_ss3('C', csi_mod, app_cursor),
        "LEFT" => encode_cursor_or_ss3('D', csi_mod, app_cursor),
        "HOME" => encode_cursor_or_ss3('H', csi_mod, app_cursor),
        "END" => encode_cursor_or_ss3('F', csi_mod, app_cursor),
        "INS" => encode_tilde_key(2, csi_mod),
        "DEL" => encode_tilde_key(3, csi_mod),
        "PGUP" => encode_tilde_key(5, csi_mod),
        "PGDN" => encode_tilde_key(6, csi_mod),
        "F1" => encode_f1_to_f4('P', csi_mod),
        "F2" => encode_f1_to_f4('Q', csi_mod),
        "F3" => encode_f1_to_f4('R', csi_mod),
        "F4" => encode_f1_to_f4('S', csi_mod),
        "F5" => encode_tilde_key(15, csi_mod),
        "F6" => encode_tilde_key(17, csi_mod),
        "F7" => encode_tilde_key(18, csi_mod),
        "F8" => encode_tilde_key(19, csi_mod),
        "F9" => encode_tilde_key(20, csi_mod),
        "F10" => encode_tilde_key(21, csi_mod),
        "F11" => encode_tilde_key(23, csi_mod),
        "F12" => encode_tilde_key(24, csi_mod),
        _ => return encode_text_input(key_name, mods, app_cursor),
    };

    mods.consume_oneshots();
    KeyOutput::Bytes(bytes)
}

/// Кодирует текстовый ввод / одиночный символ из IME или аппаратной клавиатуры с учётом `FN`, `CTRL`, `ALT`.
pub fn encode_text_input(
    text: &str,
    mods: &mut ModifiersState,
    app_cursor: bool,
) -> KeyOutput {
    if text.is_empty() {
        return KeyOutput::Noop;
    }

    if mods.fn_mod.is_active() {
        let mut chars = text.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            if let Some(out) = encode_fn_char(ch, mods, app_cursor) {
                return out;
            }
        }
    }

    let ctrl = mods.ctrl.is_active();
    let alt = mods.alt.is_active();

    let bytes = if ctrl || alt {
        let mut chars = text.chars();
        let Some(first) = chars.next() else {
            return KeyOutput::Noop;
        };
        let rest = chars.as_str();
        let mut out = Vec::with_capacity(text.len() + 2);
        if alt {
            out.push(0x1b);
        }
        if ctrl {
            if let Some(ctrl_byte) = map_ctrl_char(first) {
                out.push(ctrl_byte);
            } else {
                encode_plain_char(first, &mut out);
            }
        } else {
            encode_plain_char(first, &mut out);
        }
        if !rest.is_empty() {
            out.extend_from_slice(&normalize_plain_text(rest));
        }
        out
    } else {
        normalize_plain_text(text)
    };

    mods.consume_oneshots();
    KeyOutput::Bytes(bytes)
}

/// Кодирует последовательность клавиш в стиле макроса (`"CTRL f d"` или `"CTRL+SHIFT+TAB"`).
pub fn encode_key_combo(combo: &str, app_cursor: bool) -> Vec<KeyOutput> {
    let mut outputs = Vec::new();
    let mut mods = ModifiersState::default();

    for group in combo.split(' ').filter(|s| !s.is_empty()) {
        if group.contains('+') && group.len() > 1 {
            let parts: Vec<&str> = group.split('+').filter(|s| !s.is_empty()).collect();
            if parts.len() > 1 {
                for &part in &parts[..parts.len() - 1] {
                    apply_combo_mod(&mut mods, canonical_key_name(part));
                }
                if let Some(&last) = parts.last() {
                    let out = encode_named_key(last, &mut mods, app_cursor);
                    if out != KeyOutput::Noop {
                        outputs.push(out);
                    }
                }
                mods = ModifiersState::default();
                continue;
            }
        }

        let canon = canonical_key_name(group);
        if apply_combo_mod(&mut mods, canon) {
            continue;
        }
        let out = encode_named_key(group, &mut mods, app_cursor);
        if out != KeyOutput::Noop {
            outputs.push(out);
        }
    }
    outputs
}

fn apply_combo_mod(mods: &mut ModifiersState, canon: &str) -> bool {
    match canon {
        "CTRL" => {
            mods.ctrl = ModState::OneShot;
            true
        }
        "ALT" => {
            mods.alt = ModState::OneShot;
            true
        }
        "SHIFT" => {
            mods.shift = ModState::OneShot;
            true
        }
        "FN" => {
            mods.fn_mod = ModState::OneShot;
            true
        }
        _ => false,
    }
}

fn encode_fn_char(
    ch: char,
    mods: &mut ModifiersState,
    app_cursor: bool,
) -> Option<KeyOutput> {
    let lower = ch.to_ascii_lowercase();
    let named = match lower {
        'w' => Some("UP"),
        'a' => Some("LEFT"),
        's' => Some("DOWN"),
        'd' => Some("RIGHT"),
        'p' => Some("PGUP"),
        'n' => Some("PGDN"),
        't' => Some("TAB"),
        'i' => Some("INS"),
        '1' => Some("F1"),
        '2' => Some("F2"),
        '3' => Some("F3"),
        '4' => Some("F4"),
        '5' => Some("F5"),
        '6' => Some("F6"),
        '7' => Some("F7"),
        '8' => Some("F8"),
        '9' => Some("F9"),
        '0' => Some("F10"),
        _ => None,
    };
    if let Some(key) = named {
        let mut clean = ModifiersState::default();
        let out = encode_named_key(key, &mut clean, app_cursor);
        mods.consume_oneshots();
        return Some(out);
    }

    let result = match lower {
        'h' => KeyOutput::Bytes(b"~".to_vec()),
        'u' => KeyOutput::Bytes(b"_".to_vec()),
        'l' => KeyOutput::Bytes(b"|".to_vec()),
        'e' => KeyOutput::Bytes(b"\x1b".to_vec()),
        '.' => KeyOutput::Bytes(vec![28]),
        'b' | 'f' | 'x' => KeyOutput::Bytes(vec![0x1b, lower as u8]),
        'q' | 'k' => {
            mods.fn_mod = ModState::Off;
            mods.consume_oneshots();
            return Some(KeyOutput::ToggleToolbar);
        }
        _ => return None,
    };
    mods.consume_oneshots();
    Some(result)
}

fn canonical_key_name(raw: &str) -> &str {
    match raw {
        "ESCAPE" => "ESC",
        "CONTROL" => "CTRL",
        "SHFT" => "SHIFT",
        "RETURN" => "ENTER",
        "FUNCTION" => "FN",
        "LT" => "LEFT",
        "RT" => "RIGHT",
        "DN" => "DOWN",
        "PAGEUP" | "PAGE_UP" | "PAGE UP" | "PAGE-UP" => "PGUP",
        "PAGEDOWN" | "PAGE_DOWN" | "PAGE DOWN" | "PAGE-DOWN" => "PGDN",
        "DELETE" => "DEL",
        "BACKSPACE" => "BKSP",
        other => other,
    }
}

/// Вычисляет CSI-модификатор по `KeyHandler.transformForModifiers` (`0`, если модификаторы не активны).
fn csi_modifier(mods: &ModifiersState) -> u8 {
    let bits = (u8::from(mods.shift.is_active()))
        | (u8::from(mods.alt.is_active()) << 1)
        | (u8::from(mods.ctrl.is_active()) << 2);
    if bits == 0 {
        0
    } else {
        bits + 1
    }
}

fn encode_cursor_or_ss3(suffix: char, csi_mod: u8, app_cursor: bool) -> Vec<u8> {
    if csi_mod == 0 {
        let prefix = if app_cursor { "\x1bO" } else { "\x1b[" };
        format!("{prefix}{suffix}").into_bytes()
    } else {
        format!("\x1b[1;{csi_mod}{suffix}").into_bytes()
    }
}

fn encode_f1_to_f4(suffix: char, csi_mod: u8) -> Vec<u8> {
    if csi_mod == 0 {
        format!("\x1bO{suffix}").into_bytes()
    } else {
        format!("\x1b[1;{csi_mod}{suffix}").into_bytes()
    }
}

fn encode_tilde_key(num: u8, csi_mod: u8) -> Vec<u8> {
    if csi_mod == 0 {
        format!("\x1b[{num}~").into_bytes()
    } else {
        format!("\x1b[{num};{csi_mod}~").into_bytes()
    }
}

fn map_ctrl_char(ch: char) -> Option<u8> {
    match ch {
        'a'..='z' => Some((ch as u8) - b'a' + 1),
        'A'..='Z' => Some((ch as u8) - b'A' + 1),
        ' ' | '2' => Some(0),
        '[' | '3' => Some(27),
        '\\' | '4' => Some(28),
        ']' | '5' => Some(29),
        '^' | '6' => Some(30),
        '_' | '7' | '/' => Some(31),
        '8' => Some(127),
        _ => None,
    }
}

fn encode_plain_char(ch: char, out: &mut Vec<u8>) {
    match ch {
        '\n' => out.push(b'\r'),
        '\u{8}' => out.push(0x7f),
        c => {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
    }
}

fn normalize_plain_text(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for ch in text.chars() {
        encode_plain_char(ch, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mod_state_tap_and_lock_transitions() {
        let mut st = ModState::Off;
        let mut last = 0u64;

        st.on_tap(1000, &mut last);
        assert_eq!(st, ModState::OneShot);
        assert!(st.is_active());
        assert!(!st.is_locked());

        // Double tap within 320 ms -> Locked
        st.on_tap(1250, &mut last);
        assert_eq!(st, ModState::Locked);
        assert!(st.is_active());
        assert!(st.is_locked());

        // Locked survives consume_oneshot
        st.consume_oneshot();
        assert_eq!(st, ModState::Locked);

        // Next tap turns Locked -> Off
        st.on_tap(1500, &mut last);
        assert_eq!(st, ModState::Off);

        // Slow second tap > 320 ms turns OneShot -> Off
        st.on_tap(2000, &mut last);
        assert_eq!(st, ModState::OneShot);
        st.on_tap(2400, &mut last);
        assert_eq!(st, ModState::Off);
    }

    #[test]
    fn named_keys_and_csi_modifiers() {
        let mut mods = ModifiersState::default();
        assert_eq!(
            encode_named_key("ESC", &mut mods, false),
            KeyOutput::Bytes(b"\x1b".to_vec())
        );
        assert_eq!(
            encode_named_key("UP", &mut mods, false),
            KeyOutput::Bytes(b"\x1b[A".to_vec())
        );
        assert_eq!(
            encode_named_key("UP", &mut mods, true),
            KeyOutput::Bytes(b"\x1bOA".to_vec())
        );
        assert_eq!(
            encode_named_key("F1", &mut mods, false),
            KeyOutput::Bytes(b"\x1bOP".to_vec())
        );
        assert_eq!(
            encode_named_key("F12", &mut mods, false),
            KeyOutput::Bytes(b"\x1b[24~".to_vec())
        );
        assert_eq!(
            encode_named_key("PGUP", &mut mods, false),
            KeyOutput::Bytes(b"\x1b[5~".to_vec())
        );

        mods.ctrl = ModState::OneShot;
        mods.alt = ModState::Locked;
        assert_eq!(
            encode_named_key("RIGHT", &mut mods, false),
            KeyOutput::Bytes(b"\x1b[1;7C".to_vec())
        );
        assert_eq!(mods.ctrl, ModState::Off);
        assert_eq!(mods.alt, ModState::Locked);

        mods.alt = ModState::Off;
        mods.shift = ModState::OneShot;
        assert_eq!(
            encode_named_key("TAB", &mut mods, false),
            KeyOutput::Bytes(b"\x1b[Z".to_vec())
        );
    }

    #[test]
    fn text_input_with_ctrl_alt_fn() {
        let mut mods = ModifiersState::default();
        mods.ctrl = ModState::OneShot;
        assert_eq!(
            encode_text_input("c", &mut mods, false),
            KeyOutput::Bytes(vec![0x03])
        );
        assert_eq!(mods.ctrl, ModState::Off);

        mods.alt = ModState::OneShot;
        assert_eq!(
            encode_text_input("b", &mut mods, false),
            KeyOutput::Bytes(b"\x1bb".to_vec())
        );

        mods.ctrl = ModState::OneShot;
        mods.alt = ModState::OneShot;
        assert_eq!(
            encode_text_input("a", &mut mods, false),
            KeyOutput::Bytes(vec![0x1b, 0x01])
        );

        mods.fn_mod = ModState::OneShot;
        assert_eq!(
            encode_text_input("w", &mut mods, false),
            KeyOutput::Bytes(b"\x1b[A".to_vec())
        );
        assert_eq!(mods.fn_mod, ModState::Off);

        mods.fn_mod = ModState::Locked;
        assert_eq!(
            encode_text_input("q", &mut mods, false),
            KeyOutput::ToggleToolbar
        );
        assert_eq!(mods.fn_mod, ModState::Off);
    }

    #[test]
    fn combo_macro_encoding() {
        assert_eq!(
            encode_key_combo("CTRL+C", false),
            vec![KeyOutput::Bytes(vec![0x03])]
        );
        assert_eq!(
            encode_key_combo("CTRL f d", false),
            vec![
                KeyOutput::Bytes(vec![0x06]),
                KeyOutput::Bytes(b"d".to_vec())
            ]
        );
    }
}

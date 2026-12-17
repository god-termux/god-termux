//! Загрузка конфигурации Termux из `~/.termux/` (свойства, цвета, extra-keys, макросы, шрифт).

use std::collections::HashMap;
use std::fs;
use std::path::Path;

const TERMUX_CONFIG_DIR: &str = "/data/data/com.termux/files/home/.termux";
const DEFAULT_EXTRA_KEYS_JSON: &str = "[['ESC','/',{key: '-', popup: '|'},'HOME','UP','END','PGUP'],['TAB','CTRL','ALT','LEFT','DOWN','RIGHT','PGDN']]";

/// Описание одной кнопки на панели дополнительных клавиш.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtraKeySpec {
    pub key: String,
    pub display: String,
    pub macro_seq: Option<String>,
    pub popup: Option<Box<ExtraKeySpec>>,
}

/// Стиль отображения курсора терминала.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorStyle {
    Block,
    Underline,
    Bar,
}

/// Поведение при получении символа звонка (BEL `\x07`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BellMode {
    Vibrate,
    Beep,
    Ignore,
}

/// Палитра цветов терминала (цвета в формате `0x00RRGGBB`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorPalette {
    pub fg: u32,
    pub bg: u32,
    pub cursor: u32,
    pub ansi: [u32; 256],
}

impl ColorPalette {
    /// Стандартная тёмная схема Termux (`TerminalColorScheme.DEFAULT_COLORSCHEME`).
    pub fn default_dark() -> Self {
        Self::with_defaults(0x00FF_FFFF, 0x0000_0000, 0x00FF_FFFF)
    }

    /// Светлая схема для терминала.
    pub fn default_light() -> Self {
        Self::with_defaults(0x0000_0000, 0x00FF_FFFF, 0x0000_0000)
    }

    fn with_defaults(fg: u32, bg: u32, cursor: u32) -> Self {
        let mut ansi = [0u32; 256];
        const BASE_16: [u32; 16] = [
            0x000000, // black
            0xcd0000, // dim red
            0x00cd00, // dim green
            0xcdcd00, // dim yellow
            0x6495ed, // dim blue
            0xcd00cd, // dim magenta
            0x00cdcd, // dim cyan
            0xe5e5e5, // dim white
            0x7f7f7f, // bright black (medium grey)
            0xff0000, // bright red
            0x00ff00, // bright green
            0xffff00, // bright yellow
            0x5c5cff, // light blue
            0xff00ff, // bright magenta
            0x00ffff, // bright cyan
            0xffffff, // bright white
        ];
        ansi[..16].copy_from_slice(&BASE_16);

        let ramp = |v: usize| if v == 0 { 0u32 } else { 55 + 40 * v as u32 };
        for r in 0..6 {
            for g in 0..6 {
                for b in 0..6 {
                    let idx = 16 + r * 36 + g * 6 + b;
                    ansi[idx] = (ramp(r) << 16) | (ramp(g) << 8) | ramp(b);
                }
            }
        }
        for i in 0..24 {
            let v = 8 + 10 * i as u32;
            ansi[232 + i] = (v << 16) | (v << 8) | v;
        }
        Self {
            fg,
            bg,
            cursor,
            ansi,
        }
    }

    /// Обновляет палитру парами из `colors.properties`.
    pub fn apply_properties(&mut self, props: &[(String, String)]) {
        let mut has_cursor = false;
        for (key, value) in props {
            let trimmed = value.trim();
            let Some(color) = parse_x_color(trimmed) else {
                continue;
            };
            if key == "foreground" {
                self.fg = color;
            } else if key == "background" {
                self.bg = color;
            } else if key == "cursor" {
                self.cursor = color;
                has_cursor = true;
            } else if let Some(rest) = key.strip_prefix("color") {
                if let Ok(idx) = rest.parse::<usize>() {
                    if idx < self.ansi.len() {
                        self.ansi[idx] = color;
                    }
                }
            }
        }
        if !has_cursor {
            self.cursor = auto_cursor_for_background(self.bg);
        }
    }
}

/// Один шаг пользовательского макроса.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacroStep {
    Text(String),
    Key(String),
    DelayMs(u64),
    Clipboard,
}

/// Пользовательский макрос на панели или в радиальном меню.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroItem {
    pub name: String,
    pub steps: Vec<MacroStep>,
}

/// Полная конфигурация Termux.
#[derive(Clone, Debug)]
pub struct TermuxConfig {
    pub extra_keys: Vec<Vec<ExtraKeySpec>>,
    pub all_caps: bool,
    pub cursor_style: CursorStyle,
    pub cursor_blink_ms: u64,
    pub bell: BellMode,
    pub scrollback_rows: usize,
    pub default_font_size: f32,
    pub terminal_toolbar_height_scale: f32,
    pub palette: ColorPalette,
    pub custom_font: Option<Vec<u8>>,
    pub macros: Vec<MacroItem>,
    pub split_screen_disabled: bool,
}

impl Default for TermuxConfig {
    fn default() -> Self {
        let extra_keys = parse_extra_keys(DEFAULT_EXTRA_KEYS_JSON, "default").unwrap_or_default();
        Self {
            extra_keys,
            all_caps: true,
            cursor_style: CursorStyle::Block,
            cursor_blink_ms: 0,
            bell: BellMode::Vibrate,
            scrollback_rows: 2000,
            default_font_size: 14.0,
            terminal_toolbar_height_scale: 1.0,
            palette: ColorPalette::default_dark(),
            custom_font: None,
            macros: default_macros(),
            split_screen_disabled: false,
        }
    }
}

impl TermuxConfig {
    /// Загружает конфигурацию из `/data/data/com.termux/files/home/.termux/`.
    pub fn load() -> Self {
        Self::load_from_dir(Path::new(TERMUX_CONFIG_DIR))
    }

    /// Загружает конфигурацию из указанного каталога (при отсутствии файлов использует дефолты).
    pub fn load_from_dir(dir: &Path) -> Self {
        let _p = crate::prof::scope("cfg.load");
        let mut cfg = Self::default();

        if let Ok(props_raw) = fs::read_to_string(dir.join("termux.properties")) {
            let props = parse_properties(&props_raw);
            cfg.apply_termux_properties(&props);
        }

        if let Ok(colors_raw) = fs::read_to_string(dir.join("colors.properties")) {
            let props = parse_properties(&colors_raw);
            cfg.palette.apply_properties(&props);
        }

        if let Ok(font_bytes) = fs::read(dir.join("font.ttf")) {
            if !font_bytes.is_empty() {
                cfg.custom_font = Some(font_bytes);
            }
        }

        if let Ok(macros_raw) = fs::read_to_string(dir.join("god-macros.json")) {
            if let Ok(parsed) = parse_macros_json(&macros_raw) {
                cfg.macros = parsed;
            }
        }

        cfg
    }

    fn apply_termux_properties(&mut self, props: &[(String, String)]) {
        let mut map = HashMap::<&str, &str>::new();
        for (k, v) in props {
            map.insert(k.as_str(), v.as_str());
        }

        if let Some(v) = map.get("extra-keys-text-all-caps") {
            if let Some(b) = parse_bool_prop(v) {
                self.all_caps = b;
            }
        }

        if let Some(v) = map.get("disable-split-screen") {
            if let Some(b) = parse_bool_prop(v) {
                self.split_screen_disabled = b;
            }
        }

        let style = map
            .get("extra-keys-style")
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_else(|| "default".to_string());
        let style_name = match style.as_str() {
            "default" | "arrows-only" | "arrows-all" | "all" | "none" => style.as_str(),
            _ => "default",
        };

        let raw_extra_keys = map
            .get("extra-keys")
            .copied()
            .unwrap_or(DEFAULT_EXTRA_KEYS_JSON);
        if let Ok(parsed) = parse_extra_keys(raw_extra_keys, style_name) {
            self.extra_keys = parsed;
        } else if let Ok(fallback) = parse_extra_keys(DEFAULT_EXTRA_KEYS_JSON, style_name) {
            self.extra_keys = fallback;
        }

        if let Some(v) = map.get("terminal-cursor-style") {
            self.cursor_style = match v.trim().to_ascii_lowercase().as_str() {
                "underline" => CursorStyle::Underline,
                "bar" => CursorStyle::Bar,
                _ => CursorStyle::Block,
            };
        }

        if let Some(v) = map.get("terminal-cursor-blink-rate") {
            if let Ok(ms) = v.trim().parse::<u64>() {
                if ms == 0 || (100..=2000).contains(&ms) {
                    self.cursor_blink_ms = ms;
                }
            }
        }

        if let Some(v) = map.get("bell-character") {
            self.bell = match v.trim().to_ascii_lowercase().as_str() {
                "beep" => BellMode::Beep,
                "ignore" => BellMode::Ignore,
                "vibrate" => BellMode::Vibrate,
                _ => BellMode::Vibrate,
            };
        }

        if let Some(v) = map.get("terminal-transcript-rows") {
            if let Ok(rows) = v.trim().parse::<usize>() {
                self.scrollback_rows = rows.clamp(100, 50_000);
            }
        }

        if let Some(v) = map.get("terminal-toolbar-height") {
            if let Ok(scale) = v.trim().parse::<f32>() {
                if scale.is_finite() {
                    self.terminal_toolbar_height_scale = scale.clamp(0.4, 3.0);
                }
            }
        }
    }
}

fn parse_bool_prop(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Парсер `.properties` файлов по спецификации `java.util.Properties.load()`.
pub fn parse_properties(input: &str) -> Vec<(String, String)> {
    let logical_lines = merge_logical_property_lines(input);
    let mut out = Vec::new();
    for line in logical_lines {
        if let Some((k, v)) = parse_single_property_line(&line) {
            out.push((k, v));
        }
    }
    out
}

fn merge_logical_property_lines(input: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = String::new();
    let mut continuing = false;

    for raw_line in input.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let segment = if continuing {
            line.trim_start_matches([' ', '\t', '\x0c'])
        } else {
            line.trim_start_matches([' ', '\t', '\x0c'])
        };

        if !continuing && (segment.is_empty() || segment.starts_with('#') || segment.starts_with('!'))
        {
            continue;
        }

        let trailing_slashes = segment.bytes().rev().take_while(|&b| b == b'\\').count();
        if trailing_slashes % 2 == 1 {
            current.push_str(&segment[..segment.len() - 1]);
            continuing = true;
        } else {
            current.push_str(segment);
            result.push(std::mem::take(&mut current));
            continuing = false;
        }
    }
    if continuing && !current.is_empty() {
        result.push(current);
    }
    result
}

fn parse_single_property_line(line: &str) -> Option<(String, String)> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut escaped = false;
    let mut key_end = None;
    let mut val_start = None;

    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if b == b'=' || b == b':' {
            key_end = Some(i);
            val_start = Some(i + 1);
            break;
        }
        if b == b' ' || b == b'\t' || b == b'\x0c' {
            key_end = Some(i);
            let mut j = i + 1;
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\x0c') {
                j += 1;
            }
            if j < bytes.len() && (bytes[j] == b'=' || bytes[j] == b':') {
                j += 1;
                while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\x0c') {
                    j += 1;
                }
            }
            val_start = Some(j);
            break;
        }
        i += 1;
    }

    let (k_raw, v_raw) = match (key_end, val_start) {
        (Some(ke), Some(vs)) => (&line[..ke], line[vs..].trim_start_matches([' ', '\t', '\x0c'])),
        _ => (line, ""),
    };
    let key = unescape_java_property(k_raw);
    if key.is_empty() {
        return None;
    }
    let value = unescape_java_property(v_raw);
    Some((key, value))
}

fn unescape_java_property(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('f') => out.push('\x0c'),
            Some('u') => {
                let mut hex = String::with_capacity(4);
                for _ in 0..4 {
                    if let Some(h) = chars.next() {
                        hex.push(h);
                    }
                }
                if hex.len() == 4 {
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(decoded) = char::from_u32(code) {
                            out.push(decoded);
                        }
                    }
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Парсинг формата `extra-keys` с учётом алиасов `CONTROL_CHARS_ALIASES` и стиля отображения.
pub fn parse_extra_keys(raw: &str, style: &str) -> Result<Vec<Vec<ExtraKeySpec>>, String> {
    let json = parse_relaxed_json(raw)?;
    let JsonValue::Array(rows) = json else {
        return Err("extra-keys must be a JSON array of arrays".to_string());
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let JsonValue::Array(items) = row else {
            return Err("each extra-keys row must be an array".to_string());
        };
        let mut row_specs = Vec::with_capacity(items.len());
        for item in items {
            row_specs.push(parse_extra_key_item(&item, style)?);
        }
        out.push(row_specs);
    }
    Ok(out)
}

fn parse_extra_key_item(val: &JsonValue, style: &str) -> Result<ExtraKeySpec, String> {
    match val {
        JsonValue::String(s) => Ok(build_extra_key_from_single(s, None, None, style)),
        JsonValue::Object(entries) => {
            let mut key_val: Option<String> = None;
            let mut macro_val: Option<String> = None;
            let mut display_val: Option<String> = None;
            let mut popup_val: Option<&JsonValue> = None;

            for (k, v) in entries {
                match k.as_str() {
                    "key" => key_val = v.as_scalar_string(),
                    "macro" => macro_val = v.as_scalar_string(),
                    "display" => display_val = v.as_scalar_string(),
                    "popup" => popup_val = Some(v),
                    _ => {}
                }
            }

            let popup = match popup_val {
                Some(pv) => Some(Box::new(parse_extra_key_item(pv, style)?)),
                None => None,
            };

            match (key_val, macro_val) {
                (Some(_), Some(_)) => Err("both 'key' and 'macro' cannot be set".to_string()),
                (Some(k), None) => Ok(build_extra_key_from_single(&k, display_val, popup, style)),
                (None, Some(m)) => Ok(build_extra_key_from_macro(&m, display_val, popup, style)),
                (None, None) => Err("extra-key object must specify 'key' or 'macro'".to_string()),
            }
        }
        _ => Err("extra-key item must be a string or an object".to_string()),
    }
}

fn build_extra_key_from_single(
    raw_key: &str,
    custom_display: Option<String>,
    popup: Option<Box<ExtraKeySpec>>,
    style: &str,
) -> ExtraKeySpec {
    let key = apply_control_alias(raw_key);
    let display = custom_display.unwrap_or_else(|| map_key_display(&key, style));
    ExtraKeySpec {
        key,
        display,
        macro_seq: None,
        popup,
    }
}

fn build_extra_key_from_macro(
    raw_macro: &str,
    custom_display: Option<String>,
    popup: Option<Box<ExtraKeySpec>>,
    style: &str,
) -> ExtraKeySpec {
    let tokens: Vec<String> = raw_macro
        .split(' ')
        .filter(|s| !s.is_empty())
        .map(apply_control_alias)
        .collect();
    let joined = tokens.join(" ");
    let display = custom_display.unwrap_or_else(|| {
        tokens
            .iter()
            .map(|t| map_key_display(t, style))
            .collect::<Vec<_>>()
            .join(" ")
    });
    ExtraKeySpec {
        key: joined.clone(),
        display,
        macro_seq: Some(joined),
        popup,
    }
}

fn apply_control_alias(key: &str) -> String {
    match key {
        "ESCAPE" => "ESC".to_string(),
        "CONTROL" => "CTRL".to_string(),
        "SHFT" => "SHIFT".to_string(),
        "RETURN" => "ENTER".to_string(),
        "FUNCTION" => "FN".to_string(),
        "LT" => "LEFT".to_string(),
        "RT" => "RIGHT".to_string(),
        "DN" => "DOWN".to_string(),
        "PAGEUP" | "PAGE_UP" | "PAGE UP" | "PAGE-UP" => "PGUP".to_string(),
        "PAGEDOWN" | "PAGE_DOWN" | "PAGE DOWN" | "PAGE-DOWN" => "PGDN".to_string(),
        "DELETE" => "DEL".to_string(),
        "BACKSPACE" => "BKSP".to_string(),
        "BACKSLASH" => "\\".to_string(),
        "QUOTE" => "\"".to_string(),
        "APOSTROPHE" => "'".to_string(),
        other => other.to_string(),
    }
}

fn map_key_display(key: &str, style: &str) -> String {
    if style == "none" {
        return key.to_string();
    }

    let classic_arrows = match key {
        "LEFT" => Some("←"),
        "RIGHT" => Some("→"),
        "UP" => Some("↑"),
        "DOWN" => Some("↓"),
        _ => None,
    };
    if let Some(s) = classic_arrows {
        return s.to_string();
    }
    if key == "-" {
        return "―".to_string();
    }
    if style == "arrows-only" {
        return key.to_string();
    }

    let well_known = match key {
        "ENTER" => Some("↲"),
        "TAB" => Some("↹"),
        "BKSP" => Some("⌫"),
        "DEL" => Some("⌦"),
        "DRAWER" => Some("☰"),
        "KEYBOARD" => Some("⌨"),
        "PASTE" => Some("⎘"),
        "SCROLL" => Some("⇳"),
        _ => None,
    };
    if let Some(s) = well_known {
        return s.to_string();
    }
    if style == "default" {
        return key.to_string();
    }

    let less_known = match key {
        "HOME" => Some("⇱"),
        "END" => Some("⇲"),
        "PGUP" => Some("⇑"),
        "PGDN" => Some("⇓"),
        _ => None,
    };
    if let Some(s) = less_known {
        return s.to_string();
    }
    if style == "arrows-all" {
        return key.to_string();
    }

    if style == "all" {
        match key {
            "CTRL" => return "⎈".to_string(),
            "ALT" => return "⎇".to_string(),
            "ESC" => return "⎋".to_string(),
            _ => {}
        }
    }

    key.to_string()
}

/// Парсинг X11 / hex цветов формата `#RGB`, `#RRGGBB`, `#RRRGGGBBB`, `#RRRRGGGGBBBB`, `rgb:r/g/b`.
pub fn parse_x_color(s: &str) -> Option<u32> {
    let (body, sep_count) = if let Some(rest) = s.strip_prefix('#') {
        (rest, 0usize)
    } else if let Some(rest) = s.strip_prefix("rgb:") {
        (rest, 2usize)
    } else {
        return None;
    };

    let (r_str, g_str, b_str) = if sep_count == 0 {
        if body.is_empty() || !body.len().is_multiple_of(3) {
            return None;
        }
        let comp = body.len() / 3;
        if comp > 4 {
            return None;
        }
        (&body[..comp], &body[comp..2 * comp], &body[2 * comp..])
    } else {
        let mut parts = body.split('/');
        let r = parts.next()?;
        let g = parts.next()?;
        let b = parts.next()?;
        if parts.next().is_some() || r.is_empty() || r.len() != g.len() || r.len() != b.len() || r.len() > 4 {
            return None;
        }
        (r, g, b)
    };

    let max_val = ((1u64 << (r_str.len() * 4)) - 1) as f64;
    let r = (u32::from_str_radix(r_str, 16).ok()? as f64 * 255.0 / max_val) as u32;
    let g = (u32::from_str_radix(g_str, 16).ok()? as f64 * 255.0 / max_val) as u32;
    let b = (u32::from_str_radix(b_str, 16).ok()? as f64 * 255.0 / max_val) as u32;
    Some(((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF))
}

/// Выбирает белый или чёрный цвет курсора по воспринимаемой яркости фона (`TerminalColorScheme`).
pub fn auto_cursor_for_background(bg: u32) -> u32 {
    let r = ((bg >> 16) & 0xFF) as f64;
    let g = ((bg >> 8) & 0xFF) as f64;
    let b = (bg & 0xFF) as f64;
    let brightness = (r * r * 0.241 + g * g * 0.691 + b * b * 0.068).sqrt().floor();
    if brightness < 130.0 {
        0x00FF_FFFF
    } else {
        0x0000_0000
    }
}

fn default_macros() -> Vec<MacroItem> {
    vec![
        MacroItem {
            name: "Ctrl+C".to_string(),
            steps: vec![MacroStep::Key("CTRL+C".to_string())],
        },
        MacroItem {
            name: "Ctrl+D".to_string(),
            steps: vec![MacroStep::Key("CTRL+D".to_string())],
        },
        MacroItem {
            name: "Ctrl+Z".to_string(),
            steps: vec![MacroStep::Key("CTRL+Z".to_string())],
        },
        MacroItem {
            name: "Ctrl+L".to_string(),
            steps: vec![MacroStep::Key("CTRL+L".to_string())],
        },
        MacroItem {
            name: "Esc".to_string(),
            steps: vec![MacroStep::Key("ESC".to_string())],
        },
        MacroItem {
            name: "Tab".to_string(),
            steps: vec![MacroStep::Key("TAB".to_string())],
        },
    ]
}

struct RawMacro<'a> {
    id: String,
    label: String,
    repeat: usize,
    steps: Vec<&'a [(String, JsonValue)]>,
}

/// Разбирает `~/.termux/god-macros.json` формата `MacroStore`.
pub fn parse_macros_json(raw: &str) -> Result<Vec<MacroItem>, String> {
    let root = parse_relaxed_json(raw)?;
    let Some(entries) = root.as_object() else {
        return Err("god-macros.json root must be an object".to_string());
    };
    let Some(JsonValue::Array(arr)) = entries.iter().find(|(k, _)| k == "macros").map(|(_, v)| v)
    else {
        return Ok(default_macros());
    };

    let mut raw_macros = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let id = obj_str(obj, "id").unwrap_or_default();
        let label = obj_str(obj, "label").unwrap_or_else(|| "?".to_string());
        let repeat = obj_u64(obj, "repeat").unwrap_or(1).clamp(1, 99) as usize;
        let mut steps = Vec::new();
        if let Some(JsonValue::Array(st_arr)) = obj.iter().find(|(k, _)| k == "steps").map(|(_, v)| v) {
            for s in st_arr {
                if let Some(so) = s.as_object() {
                    steps.push(so);
                }
            }
        }
        raw_macros.push(RawMacro {
            id,
            label,
            repeat,
            steps,
        });
    }

    let mut by_id = HashMap::<String, usize>::new();
    for (idx, m) in raw_macros.iter().enumerate() {
        if !m.id.is_empty() {
            by_id.insert(m.id.clone(), idx);
        }
    }

    let mut items = Vec::with_capacity(raw_macros.len());
    for idx in 0..raw_macros.len() {
        let mut expanded = Vec::new();
        expand_raw_macro(&raw_macros, &by_id, idx, 0, &mut expanded);
        items.push(MacroItem {
            name: raw_macros[idx].label.clone(),
            steps: expanded,
        });
    }
    Ok(items)
}

fn expand_raw_macro(
    all: &[RawMacro<'_>],
    by_id: &HashMap<String, usize>,
    idx: usize,
    depth: usize,
    out: &mut Vec<MacroStep>,
) {
    if depth > 8 {
        return;
    }
    let m = &all[idx];
    for _ in 0..m.repeat {
        for s in &m.steps {
            let kind = obj_str(s, "t").unwrap_or_else(|| "key".to_string());
            match kind.as_str() {
                "delay" => {
                    let ms = obj_u64(s, "ms").unwrap_or(100).min(60_000);
                    out.push(MacroStep::DelayMs(ms));
                }
                "text" => {
                    if let Some(txt) = obj_str(s, "s") {
                        if !txt.is_empty() {
                            out.push(MacroStep::Text(txt));
                        }
                    }
                }
                "clip" => out.push(MacroStep::Clipboard),
                "combo" => {
                    let mods = obj_str(s, "mods").unwrap_or_default();
                    let k = obj_str(s, "k").unwrap_or_default();
                    if !k.is_empty() {
                        let full = if mods.trim().is_empty() {
                            k
                        } else {
                            format!("{}+{}", mods.trim(), k)
                        };
                        out.push(MacroStep::Key(full));
                    }
                }
                "hold" => {
                    let k = obj_str(s, "k").unwrap_or_default();
                    let ms = obj_u64(s, "ms").unwrap_or(100).min(60_000);
                    if !k.is_empty() {
                        out.push(MacroStep::Key(k));
                    }
                    if ms > 0 {
                        out.push(MacroStep::DelayMs(ms));
                    }
                }
                "macro" => {
                    if let Some(target_id) = obj_str(s, "s") {
                        if let Some(&target_idx) = by_id.get(&target_id) {
                            expand_raw_macro(all, by_id, target_idx, depth + 1, out);
                        }
                    }
                }
                _ => {
                    let action = obj_str(s, "a").unwrap_or_else(|| "tap".to_string());
                    if action != "up" {
                        if let Some(k) = obj_str(s, "k") {
                            if !k.is_empty() {
                                out.push(MacroStep::Key(k));
                            }
                        }
                    }
                }
            }
        }
    }
}

fn obj_str(obj: &[(String, JsonValue)], key: &str) -> Option<String> {
    obj.iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| v.as_scalar_string())
}

fn obj_u64(obj: &[(String, JsonValue)], key: &str) -> Option<u64> {
    obj.iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| match v {
            JsonValue::Number(n) if *n >= 0.0 => Some(*n as u64),
            JsonValue::String(s) => s.trim().parse::<u64>().ok(),
            _ => None,
        })
}

/// Упрощённое JSON-дерево для relaxed-парсера.
#[derive(Clone, Debug, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            Self::Object(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_scalar_string(&self) -> Option<String> {
        match self {
            Self::String(s) => Some(s.clone()),
            Self::Bool(b) => Some(b.to_string()),
            Self::Number(n) => {
                if n.fract() == 0.0 {
                    Some(format!("{}", *n as i64))
                } else {
                    Some(n.to_string())
                }
            }
            _ => None,
        }
    }
}

/// Парсер relaxed-JSON (как Android `org.json.JSONTokener`):
/// поддерживает `"..."` и `'...'` строки, некавыченные ключи объектов и некавыченные строковые значения.
pub fn parse_relaxed_json(input: &str) -> Result<JsonValue, String> {
    let mut parser = RelaxedJsonParser {
        chars: input.chars().collect(),
        pos: 0,
    };
    parser.skip_ws();
    let val = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos < parser.chars.len() {
        return Err(format!(
            "unexpected trailing token at position {}",
            parser.pos
        ));
    }
    Ok(val)
}

struct RelaxedJsonParser {
    chars: Vec<char>,
    pos: usize,
}

impl RelaxedJsonParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() || ch == '\u{feff}' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.skip_ws();
        match self.peek() {
            Some('{') => self.parse_object(),
            Some('[') => self.parse_array(),
            Some(q @ ('"' | '\'')) => Ok(JsonValue::String(self.parse_quoted_string(q)?)),
            Some(_) => self.parse_unquoted_value(),
            None => Err("unexpected end of JSON input".to_string()),
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, String> {
        self.next(); // '['
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(']') {
                self.next();
                return Ok(JsonValue::Array(items));
            }
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.next();
                }
                Some(']') => {
                    self.next();
                    return Ok(JsonValue::Array(items));
                }
                other => {
                    return Err(format!(
                        "expected ',' or ']' in array at {}, got {:?}",
                        self.pos, other
                    ))
                }
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        self.next(); // '{'
        let mut entries = Vec::new();
        loop {
            self.skip_ws();
            if self.peek() == Some('}') {
                self.next();
                return Ok(JsonValue::Object(entries));
            }
            let key = match self.peek() {
                Some(q @ ('"' | '\'')) => self.parse_quoted_string(q)?,
                Some(_) => self.parse_unquoted_key()?,
                None => return Err("unterminated object".to_string()),
            };
            self.skip_ws();
            match self.next() {
                Some(':') => {}
                other => {
                    return Err(format!(
                        "expected ':' after key '{}' at {}, got {:?}",
                        key, self.pos, other
                    ))
                }
            }
            let value = self.parse_value()?;
            entries.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.next();
                }
                Some('}') => {
                    self.next();
                    return Ok(JsonValue::Object(entries));
                }
                other => {
                    return Err(format!(
                        "expected ',' or '}}' in object at {}, got {:?}",
                        self.pos, other
                    ))
                }
            }
        }
    }

    fn parse_quoted_string(&mut self, quote: char) -> Result<String, String> {
        self.next(); // opening quote
        let mut out = String::new();
        let mut utf16_buf = [0u16; 2];

        while let Some(ch) = self.next() {
            if ch == quote {
                return Ok(out);
            }
            if ch != '\\' {
                out.push(ch);
                continue;
            }
            let Some(esc) = self.next() else {
                return Err("unterminated escape sequence".to_string());
            };
            match esc {
                '"' => out.push('"'),
                '\'' => out.push('\''),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000c}'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let code = self.read_hex4()?;
                    if (0xD800..=0xDBFF).contains(&code)
                        && self.peek() == Some('\\')
                        && self.chars.get(self.pos + 1) == Some(&'u')
                    {
                        self.pos += 2;
                        let low = self.read_hex4()?;
                        utf16_buf[0] = code;
                        utf16_buf[1] = low;
                        for r in char::decode_utf16(utf16_buf) {
                            out.push(r.unwrap_or(char::REPLACEMENT_CHARACTER));
                        }
                    } else if let Some(decoded) = char::from_u32(code as u32) {
                        out.push(decoded);
                    } else {
                        out.push(char::REPLACEMENT_CHARACTER);
                    }
                }
                other => out.push(other),
            }
        }
        Err(format!("unterminated string starting with {}", quote))
    }

    fn read_hex4(&mut self) -> Result<u16, String> {
        let mut val = 0u16;
        for _ in 0..4 {
            let Some(ch) = self.next() else {
                return Err("incomplete \\uXXXX escape".to_string());
            };
            let digit = ch
                .to_digit(16)
                .ok_or_else(|| format!("invalid hex digit '{}' in \\uXXXX", ch))?;
            val = (val << 4) | (digit as u16);
        }
        Ok(val)
    }

    fn parse_unquoted_key(&mut self) -> Result<String, String> {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if matches!(ch, ':' | ',' | '}' | ']' | '{' | '[') {
                break;
            }
            self.pos += 1;
        }
        let raw: String = self.chars[start..self.pos].iter().collect();
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            Err(format!("empty object key at {}", start))
        } else {
            Ok(trimmed)
        }
    }

    fn parse_unquoted_value(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if matches!(ch, ',' | ']' | '}' | ':' | '[' | '{' | '"' | '\'') {
                break;
            }
            self.pos += 1;
        }
        let raw: String = self.chars[start..self.pos].iter().collect();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(format!("empty value at {}", start));
        }
        if trimmed == "null" {
            return Ok(JsonValue::Null);
        }
        if trimmed == "true" {
            return Ok(JsonValue::Bool(true));
        }
        if trimmed == "false" {
            return Ok(JsonValue::Bool(false));
        }
        if is_json_number_literal(trimmed) {
            if let Ok(n) = trimmed.parse::<f64>() {
                return Ok(JsonValue::Number(n));
            }
        }
        Ok(JsonValue::String(trimmed.to_string()))
    }
}

fn is_json_number_literal(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() {
        return false;
    }
    let first = if b[0] == b'-' {
        if b.len() == 1 {
            return false;
        }
        b[1]
    } else {
        b[0]
    };
    first.is_ascii_digit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_relaxed_json_default_and_single_quotes() {
        let input = "[[ESC, TAB, {key: '-', popup: '|'}, {macro: \"ALT a\", display: A-a}]]";
        let keys = parse_extra_keys(input, "default").unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].len(), 4);
        assert_eq!(keys[0][0].key, "ESC");
        assert_eq!(keys[0][0].display, "ESC");
        assert_eq!(keys[0][1].display, "↹");
        assert_eq!(keys[0][2].key, "-");
        assert_eq!(keys[0][2].display, "―");
        assert_eq!(keys[0][2].popup.as_ref().unwrap().key, "|");
        assert_eq!(keys[0][3].macro_seq.as_deref(), Some("ALT a"));
        assert_eq!(keys[0][3].display, "A-a");
    }

    #[test]
    fn parses_multiline_termux_properties_and_backslash() {
        let props_text = r#"
# comment
allow-external-apps = true
extra-keys-style = arrows-all
extra-keys-text-all-caps = false
terminal-cursor-style = bar
terminal-cursor-blink-rate = 650
bell-character = beep
terminal-transcript-rows = 5000
terminal-toolbar-height = 1.25
extra-keys = [ \
  [ \
    { key: '/', popup: '\\\\' }, \
    ESCAPE, PAGE_UP, BACKSLASH \
  ] \
]
"#;
        let props = parse_properties(props_text);
        let mut cfg = TermuxConfig::default();
        cfg.apply_termux_properties(&props);

        assert!(!cfg.all_caps);
        assert_eq!(cfg.cursor_style, CursorStyle::Bar);
        assert_eq!(cfg.cursor_blink_ms, 650);
        assert_eq!(cfg.bell, BellMode::Beep);
        assert_eq!(cfg.scrollback_rows, 5000);
        assert!((cfg.terminal_toolbar_height_scale - 1.25).abs() < 1e-6);

        assert_eq!(cfg.extra_keys.len(), 1);
        assert_eq!(cfg.extra_keys[0][0].key, "/");
        assert_eq!(cfg.extra_keys[0][0].popup.as_ref().unwrap().key, "\\");
        assert_eq!(cfg.extra_keys[0][1].key, "ESC");
        assert_eq!(cfg.extra_keys[0][2].key, "PGUP");
        assert_eq!(cfg.extra_keys[0][2].display, "⇑");
        assert_eq!(cfg.extra_keys[0][3].key, "\\");
    }

    #[test]
    fn parses_colors_properties_formats_and_autocontrast() {
        let mut pal = ColorPalette::default_dark();
        let props = parse_properties(
            "foreground=#abc\nbackground=#f0f4f8\ncolor1=#123456\ncolor2=#ffff00008080\ncolor3=rgb:ff/00/80\n",
        );
        pal.apply_properties(&props);
        assert_eq!(pal.fg, 0xaa_bb_cc);
        assert_eq!(pal.bg, 0xf0_f4_f8);
        assert_eq!(pal.ansi[1], 0x12_34_56);
        assert_eq!(pal.ansi[2], 0xff_00_80);
        assert_eq!(pal.ansi[3], 0xff_00_80);
        // Light background -> black cursor
        assert_eq!(pal.cursor, 0x00_00_00);

        let mut dark_pal = ColorPalette::default_light();
        let dark_props = parse_properties("background=#101216\n");
        dark_pal.apply_properties(&dark_props);
        // Dark background -> white cursor
        assert_eq!(dark_pal.cursor, 0xff_ff_ff);
    }

    #[test]
    fn parses_god_macros_json_with_chains_and_escaped_slash() {
        let json = r#"{
          "macros": [
            {"id": "1", "label": "Ctrl+C", "repeat": 1, "steps": [{"t": "combo", "mods": "CTRL", "k": "C"}]},
            {"id": "2", "label": "remote", "repeat": 1, "steps": [{"t": "text", "s": "\/remote-control\r"}]},
            {"id": "3", "label": "chain", "repeat": 2, "steps": [
              {"t": "macro", "s": "1"},
              {"t": "delay", "ms": 50},
              {"t": "clip"}
            ]}
          ]
        }"#;
        let macros = parse_macros_json(json).unwrap();
        assert_eq!(macros.len(), 3);
        assert_eq!(macros[0].steps, vec![MacroStep::Key("CTRL+C".into())]);
        assert_eq!(
            macros[1].steps,
            vec![MacroStep::Text("/remote-control\r".into())]
        );
        assert_eq!(
            macros[2].steps,
            vec![
                MacroStep::Key("CTRL+C".into()),
                MacroStep::DelayMs(50),
                MacroStep::Clipboard,
                MacroStep::Key("CTRL+C".into()),
                MacroStep::DelayMs(50),
                MacroStep::Clipboard,
            ]
        );
    }

    #[test]
    fn load_from_missing_dir_returns_safe_defaults() {
        let cfg = TermuxConfig::load_from_dir(Path::new("/nonexistent/termux/config/dir"));
        assert_eq!(cfg.extra_keys.len(), 2);
        assert_eq!(cfg.extra_keys[0].len(), 7);
        assert_eq!(cfg.extra_keys[1].len(), 7);
        assert!(cfg.all_caps);
        assert_eq!(cfg.cursor_style, CursorStyle::Block);
        assert_eq!(cfg.bell, BellMode::Vibrate);
        assert!(cfg.custom_font.is_none());
        assert!(!cfg.macros.is_empty());
    }
}

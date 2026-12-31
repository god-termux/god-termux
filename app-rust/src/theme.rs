//! Цветовая палитра интерфейса god-termux (светлая и тёмная темы из SPEC-UI.md).

use gpui::{Hsla, Rgba};

/// Переводит цвет из Android-формата `0xAARRGGBB` в [`Rgba`].
#[inline]
pub fn argb_rgba(v: u32) -> Rgba {
    let [a, r, g, b] = v.to_be_bytes().map(|c| f32::from(c) / 255.0);
    Rgba { r, g, b, a }
}

/// Переводит цвет из Android-формата `0xAARRGGBB` в [`Hsla`] (GPUI).
///
/// В GPUI `rgba(0xRRGGBBAA)` хранит альфу в младшем байте, тогда как в
/// ресурсах Android и `SPEC-UI.md` используется формат `#AARRGGBB`.
#[inline]
pub fn argb(v: u32) -> Hsla {
    argb_rgba(v).into()
}

/// Палитра элементов интерфейса Termux, перенесённая из `god_colors.xml`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemePalette {
    pub is_dark: bool,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub bg: Hsla,
    pub surface: Hsla,
    pub surface2: Hsla,
    pub outline: Hsla,
    pub text: Hsla,
    pub text2: Hsla,
    pub accent_soft: Hsla,
    pub glass: Hsla,
    pub glass2: Hsla,
    pub glass_line: Hsla,
    pub handle: Hsla,
    pub handle_line: Hsla,
    pub scrim: Hsla,
    pub danger: Hsla,
    pub toolbar_bg: Hsla,
}

impl ThemePalette {
    /// Основная тёмная палитра (`values-night/god_colors.xml`).
    pub fn dark() -> Self {
        Self {
            is_dark: true,
            accent: argb(0xFF7AA7FF),
            on_accent: argb(0xFF0B1220),
            bg: argb(0xFF0E0F12),
            surface: argb(0xFF1A1C21),
            surface2: argb(0xFF23262D),
            outline: argb(0xFF2C2F36),
            text: argb(0xFFEDEEF0),
            text2: argb(0xFF9AA0AA),
            accent_soft: argb(0x337AA7FF),
            glass: argb(0xE61A1C21),
            glass2: argb(0x9923262D),
            glass_line: argb(0x33FFFFFF),
            handle: argb(0x2A1A1C21),
            handle_line: argb(0x1AFFFFFF),
            scrim: argb(0x88000000),
            danger: argb(0xFFFF5A66),
            toolbar_bg: argb(0xFF000000),
        }
    }

    /// Светлая палитра (`values/god_colors.xml`).
    pub fn light() -> Self {
        Self {
            is_dark: false,
            accent: argb(0xFF2F6BFF),
            on_accent: argb(0xFFFFFFFF),
            bg: argb(0xFFF3F4F7),
            surface: argb(0xFFFFFFFF),
            surface2: argb(0xFFECEEF3),
            outline: argb(0xFFE3E5EA),
            text: argb(0xFF16181D),
            text2: argb(0xFF646B76),
            accent_soft: argb(0x1F2F6BFF),
            glass: argb(0xE6FFFFFF),
            glass2: argb(0x99ECEEF3),
            glass_line: argb(0x33FFFFFF),
            handle: argb(0x26FFFFFF),
            handle_line: argb(0x1AFFFFFF),
            scrim: argb(0x55000000),
            danger: argb(0xFFD32F2F),
            toolbar_bg: argb(0xFF000000),
        }
    }

    /// Прозрачные клавиши поверх терминала с этими цветами фона и текста.
    pub fn glass(mut self, bg: u32, fg: u32) -> Self {
        let mix = |k: f32| {
            let part = |shift: u32| ((bg >> shift & 255) as f32 * (1.0 - k) + (fg >> shift & 255) as f32 * k) as u32;
            argb(0xFF00_0000 | part(16) << 16 | part(8) << 8 | part(0))
        };
        let ink = argb(0xFF00_0000 | fg);
        // Затемнение под клавишами: иначе подписи сливаются со строками терминала.
        (self.bg, self.toolbar_bg) = (ink.opacity(0.0), ink.opacity(0.0));
        self.scrim = argb(0xFF00_0000 | bg).opacity(0.4);
        (self.surface, self.surface2, self.glass2) = (mix(0.17).opacity(0.5), mix(0.17).opacity(0.5), mix(0.17).opacity(0.5));
        (self.text, self.text2, self.outline) = (ink, ink.opacity(0.7), ink.opacity(0.14));
        self
    }

    /// Возвращает тёмную или светлую палитру по флагу `dark`.
    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self::dark()
        } else {
            Self::light()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argb_extracts_channels_in_android_order() {
        let c = argb_rgba(0x337AA7FF);
        assert!((c.a - (0x33 as f32 / 255.0)).abs() < 1e-5);
        assert!((c.r - (0x7A as f32 / 255.0)).abs() < 1e-5);
        assert!((c.g - (0xA7 as f32 / 255.0)).abs() < 1e-5);
        assert!((c.b - 1.0).abs() < 1e-5);
    }
}

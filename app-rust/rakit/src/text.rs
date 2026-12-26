//! Текст: что раскладке нужно от шрифтов, и кэш измеренных строк.
use crate::style::{FontStyle, Style};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontId(pub u32);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FontMetrics {
    /// Целые пиксели над и под базовой линией, как в браузере.
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    pub x_height: f32,
    /// Средняя и наибольшая ширина знака: из них размер текстового поля.
    pub avg_width: f32,
    pub max_width: f32,
}

/// Глиф после шейпинга. `start` это байт начала его кластера в тексте.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Glyph {
    pub id: u32,
    pub start: u32,
    pub advance: f32,
    pub dx: f32,
    /// Вверх от базовой линии.
    pub dy: f32,
}

/// Кусок контура глифа: y вниз, ноль на базовой линии.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

/// Движок текста. В God Terminal это GPUI, в тестах skrifa и harfrust.
pub trait TextEngine: Send {
    /// Добавляет файл шрифта из `@font-face` под именем семейства.
    fn add_font(&mut self, family: &str, weight: (u16, u16), italic: bool, data: Arc<Vec<u8>>) -> Result<(), String>;
    /// Шрифты для списка семейств: первый основной, остальные запасные.
    fn select(&mut self, families: &[Arc<str>], weight: u16, italic: bool) -> Vec<FontId>;
    fn has_glyph(&mut self, font: FontId, c: char) -> bool;
    fn metrics(&mut self, font: FontId, size: f32) -> FontMetrics;
    fn shape(&mut self, font: FontId, size: f32, text: &str) -> Vec<Glyph>;
    /// Контур глифа, если движок его знает.
    fn outline(&mut self, _font: FontId, _size: f32, _glyph: u32) -> Option<Vec<Seg>> {
        None
    }
}

type FontKey = (Arc<Vec<Arc<str>>>, u16, bool);

/// Измеренный кусок текста одним шрифтом.
pub struct Run {
    pub font: FontId,
    /// Байты в исходном тексте.
    pub start: usize,
    pub end: usize,
    pub glyphs: Arc<Vec<Glyph>>,
}

pub struct Shaper {
    pub engine: Box<dyn TextEngine>,
    fonts: HashMap<FontKey, Arc<Vec<FontId>>>,
    metrics: HashMap<(FontId, u32), FontMetrics>,
    runs: HashMap<(FontId, u32, Box<str>), (Arc<Vec<Glyph>>, u32)>,
    /// Знаки, которые в шрифте есть. Отказ не хранится: шрифт иероглифов
    /// читается позже остальных.
    known: HashSet<(FontId, char)>,
    age: u32,
}

const MAX_RUNS: usize = 20_000;

impl Shaper {
    pub fn new(engine: Box<dyn TextEngine>) -> Shaper {
        Shaper { engine, fonts: HashMap::new(), metrics: HashMap::new(), runs: HashMap::new(), known: HashSet::new(), age: 0 }
    }
    /// Забывает всё измеренное: набор шрифтов изменился.
    pub fn reset(&mut self) {
        self.fonts.clear();
        self.metrics.clear();
        self.runs.clear();
        self.known.clear();
    }
    /// Раз за раскладку: старые строки уходят из кэша.
    pub fn tick(&mut self) {
        self.age += 1;
        if self.runs.len() > MAX_RUNS {
            let keep = self.age.saturating_sub(2);
            self.runs.retain(|_, r| r.1 >= keep);
        }
    }
    pub fn fonts(&mut self, s: &Style) -> Arc<Vec<FontId>> {
        let key = (s.font_family.clone(), s.weight(), s.font_style != FontStyle::Normal);
        if let Some(f) = self.fonts.get(&key) {
            return f.clone();
        }
        let f = Arc::new(self.engine.select(&key.0, key.1, key.2));
        self.fonts.insert(key, f.clone());
        f
    }
    pub fn metrics(&mut self, s: &Style) -> FontMetrics {
        match self.fonts(s).first() {
            Some(f) => self.font_metrics(*f, s.fs()),
            None => FontMetrics::default(),
        }
    }
    pub fn font_metrics(&mut self, f: FontId, size: f32) -> FontMetrics {
        let engine = &mut self.engine;
        *self.metrics.entry((f, size.to_bits())).or_insert_with(|| engine.metrics(f, size))
    }
    /// Делит текст на куски по шрифтам и измеряет их.
    pub fn shape(&mut self, s: &Style, text: &str) -> Vec<Run> {
        let fonts = self.fonts(s);
        let mut out: Vec<Run> = Vec::new();
        let Some(&main) = fonts.first() else { return out };
        let mut start = 0;
        let mut current = None;
        for (i, c) in text.char_indices() {
            let font = if c <= ' ' {
                // Пробел остаётся в шрифте текста вокруг. В наборах знаков его бывает нет.
                current.filter(|f| *f == main || self.engine.has_glyph(*f, ' ')).unwrap_or(main)
            } else if fonts.len() == 1 {
                main
            } else {
                // Знак, которого нет нигде, рисует основной шрифт.
                fonts.iter().copied().find(|f| self.known.contains(&(*f, c)) || self.engine.has_glyph(*f, c) && self.known.insert((*f, c))).unwrap_or(main)
            };
            // Составные знаки остаются со своей буквой.
            let joins = matches!(c as u32, 0x300..=0x36f | 0x200d | 0xfe00..=0xfe0f);
            if current.is_some_and(|f| f != font) && !joins {
                self.push_run(&mut out, current.unwrap_or(main), s.fs(), text, start, i);
                start = i;
                current = Some(font);
            } else if current.is_none() {
                current = Some(font);
            }
        }
        if start < text.len() {
            self.push_run(&mut out, current.unwrap_or(main), s.fs(), text, start, text.len());
        }
        out
    }
    fn push_run(&mut self, out: &mut Vec<Run>, font: FontId, size: f32, text: &str, start: usize, end: usize) {
        let part = &text[start..end];
        let key = (font, size.to_bits(), Box::from(part));
        let age = self.age;
        let engine = &mut self.engine;
        let entry = self.runs.entry(key).or_insert_with(|| (Arc::new(engine.shape(font, size, part)), age));
        entry.1 = age;
        out.push(Run { font, start, end, glyphs: entry.0.clone() });
    }
    pub fn width(&mut self, s: &Style, text: &str) -> f32 {
        let gap = s.letter_spacing.or0(0.0);
        let glyphs: f32 = self.shape(s, text).iter().flat_map(|r| r.glyphs.iter()).map(|c| c.advance).sum();
        glyphs + gap * text.chars().count() as f32
    }
}

/// Высота строки в пикселях.
pub fn line_height(s: &Style, m: &FontMetrics) -> f32 {
    use crate::style::LineHeight::*;
    match &s.line_height {
        Normal => m.ascent + m.descent + m.line_gap,
        Num(n) => n * s.fs(),
        Len(l) => l.or0(0.0),
    }
}

//! Движок текста на skrifa и harfrust. Меряет строки как Chrome и отдаёт
//! контуры глифов, поэтому работает и без GPUI.
use crate::text::{FontId, FontMetrics, Glyph, Seg, TextEngine};
use skrifa::instance::{Location, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId, MetadataProvider};
use std::collections::HashMap;
use std::sync::Arc;

/// Файл шрифта. Системные отображены в память: читаются только нужные страницы, и ядро
/// может их выбросить, а прочитанный в кучу файл (у иероглифов 32 МБ) занимал бы её целиком.
#[derive(Clone)]
enum Bytes {
    Read(Arc<Vec<u8>>),
    Mapped(Arc<memmap2::Mmap>),
}

impl Bytes {
    fn map(path: &str) -> std::io::Result<Self> {
        let file = std::fs::File::open(path)?;
        // SAFETY: системный раздел только для чтения, файл под отображением не изменится.
        Ok(Self::Mapped(Arc::new(unsafe { memmap2::Mmap::map(&file)? })))
    }
}

impl std::ops::Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Read(data) => data,
            Self::Mapped(data) => data,
        }
    }
}

struct Face {
    family: String,
    weight: (u16, u16),
    italic: bool,
    data: Bytes,
    shaper: Arc<harfrust::ShaperData>,
    /// Есть ли у шрифта ось толщины.
    variable: bool,
    /// Для копии переменного шрифта: с какого шрифта снята и её толщина.
    of: Option<(u32, u16)>,
    location: Location,
    instance: Option<harfrust::ShaperInstance>,
}

#[derive(Default)]
pub struct FileFonts {
    faces: Vec<Face>,
    /// Шрифты позади всех семейств, по порядку.
    pub fallbacks: Vec<FontId>,
    /// Номер ещё не прочитанного шрифта иероглифов.
    late: Option<u32>,
    /// Готовые планы шейпинга: их сборка дороже самой строки.
    plans: HashMap<(u32, harfrust::Script), harfrust::ShapePlan>,
}

/// Файлы Android: имя в CSS, толщина и путь.
const SYSTEM: &[(&str, (u16, u16), bool, &str)] = &[
    ("sans-serif", (100, 900), false, "/system/fonts/Roboto-Regular.ttf"),
    ("sans-serif", (700, 700), false, "/system/fonts/Roboto-Bold.ttf"),
    ("sans-serif", (100, 900), true, "/system/fonts/Roboto-Italic.ttf"),
    ("serif", (400, 400), false, "/system/fonts/NotoSerif-Regular.ttf"),
    ("serif", (700, 700), false, "/system/fonts/NotoSerif-Bold.ttf"),
    ("monospace", (400, 400), false, "/system/fonts/DroidSansMono.ttf"),
    ("symbols", (400, 400), false, "/system/fonts/NotoSansSymbols-Regular-Subsetted.ttf"),
    ("symbols2", (400, 400), false, "/system/fonts/NotoSansSymbols-Regular-Subsetted2.ttf"),
];
/// Большой шрифт иероглифов читается, когда такой знак встретился.
const LATE: &str = "/system/fonts/NotoSansCJK-Regular.ttc";
/// Письменности этого шрифта. Стрелок, значков и эмодзи в нём искать не
/// стоит: чтение 32 МБ заметно, а рисуют их другие шрифты.
fn is_late(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x11ff | 0x2e80..=0x9fff | 0xa960..=0xa97f | 0xac00..=0xd7ff | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xffef | 0x1b000..=0x1b16f | 0x1f200..=0x1f2ff | 0x20000..=0x3ffff)
}

impl FileFonts {
    pub fn new() -> Self {
        Self::default()
    }

    /// Добавляет шрифты Android под именами `sans-serif`, `serif` и
    /// `monospace` и ставит их запасными.
    pub fn with_system(mut self) -> Self {
        for (family, weight, italic, path) in SYSTEM {
            let Ok(data) = Bytes::map(path) else { continue };
            let _ = self.add(family, *weight, *italic, data);
        }
        for family in ["sans-serif", "symbols", "symbols2"] {
            if let Some(i) = self.faces.iter().position(|f| f.family == family) {
                self.fallbacks.push(FontId(i as u32));
            }
        }
        // Место шрифта занимает пустая запись.
        if let Some(first) = self.faces.first().filter(|_| std::path::Path::new(LATE).exists()) {
            let shaper = first.shaper.clone();
            let id = self.faces.len() as u32;
            self.faces.push(Face {
                family: "cjk".into(),
                weight: (400, 400),
                italic: false,
                data: Bytes::Read(Arc::default()),
                shaper,
                variable: false,
                of: None,
                location: Location::default(),
                instance: None,
            });
            self.late = Some(id);
            self.fallbacks.push(FontId(id));
        }
        self
    }

    /// Файл шрифта и толщина копии переменного шрифта.
    pub fn source(&self, font: FontId) -> Option<(&[u8], u16, bool)> {
        let f = self.faces.get(font.0 as usize)?;
        Some((&f.data, f.of.map_or(f.weight.0, |o| o.1), f.italic))
    }

    fn add(&mut self, family: &str, weight: (u16, u16), italic: bool, data: Bytes) -> Result<(), String> {
        let font = open(&data)?;
        let shaper = Arc::new(harfrust::ShaperData::new(&font));
        let variable = weight.0 < weight.1 && font.axes().iter().any(|a| a.tag() == skrifa::Tag::new(b"wght"));
        self.faces.push(Face {
            family: family.to_ascii_lowercase(),
            weight,
            italic,
            data,
            shaper,
            variable,
            of: None,
            location: Location::default(),
            instance: None,
        });
        Ok(())
    }

    /// Копия переменного шрифта нужной толщины.
    fn at_weight(&mut self, i: usize, weight: u16) -> FontId {
        let f = &self.faces[i];
        if !f.variable {
            return FontId(i as u32);
        }
        let w = weight.clamp(f.weight.0, f.weight.1);
        if let Some(k) = self.faces.iter().position(|f| f.of == Some((i as u32, w))) {
            return FontId(k as u32);
        }
        let Ok(font) = FontRef::new(&f.data) else { return FontId(i as u32) };
        let copy = Face {
            family: String::new(),
            weight: f.weight,
            italic: f.italic,
            data: f.data.clone(),
            shaper: f.shaper.clone(),
            variable: false,
            of: Some((i as u32, w)),
            location: font.axes().location([("wght", w as f32)]),
            instance: Some(harfrust::ShaperInstance::from_variations(&font, [("wght", w as f32)])),
        };
        self.faces.push(copy);
        FontId(self.faces.len() as u32 - 1)
    }
}

fn distance(face: (u16, u16), want: u16) -> (u8, u16) {
    if (face.0..=face.1).contains(&want) {
        return (0, 0);
    }
    let w = if want < face.0 { face.0 } else { face.1 };
    // Правило CSS: лёгкие ищут сначала легче, жирные сначала жирнее.
    let lighter = w < want;
    let good = if want > 500 { !lighter } else { lighter || (want >= 400 && w <= 500) };
    (1 + !good as u8, w.abs_diff(want))
}

struct Pen(Vec<Seg>);
impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.push(Seg::Move(x, -y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.push(Seg::Line(x, -y));
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.push(Seg::Quad(a, -b, x, -y));
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.push(Seg::Cubic(a, -b, c, -d, x, -y));
    }
    fn close(&mut self) {
        self.0.push(Seg::Close);
    }
}

fn open(data: &[u8]) -> Result<FontRef<'_>, String> {
    FontRef::from_index(data, 0).map_err(|e| e.to_string())
}

impl TextEngine for FileFonts {
    fn add_font(&mut self, family: &str, weight: (u16, u16), italic: bool, data: Arc<Vec<u8>>) -> Result<(), String> {
        self.add(family, weight, italic, Bytes::Read(data))
    }
    fn select(&mut self, families: &[Arc<str>], weight: u16, italic: bool) -> Vec<FontId> {
        let mut out = Vec::new();
        for f in families {
            let f = f.to_ascii_lowercase();
            let f = if matches!(&*f, "system-ui" | "roboto" | "arial" | "helvetica") && !self.faces.iter().any(|x| x.family == f) { "sans-serif" } else { &*f };
            let best = (0..self.faces.len())
                .filter(|i| self.faces[*i].of.is_none() && self.faces[*i].family == f)
                .min_by_key(|i| (self.faces[*i].italic != italic, distance(self.faces[*i].weight, weight)));
            if let Some(i) = best {
                out.push(self.at_weight(i, weight));
            }
        }
        for f in self.fallbacks.clone() {
            out.push(self.at_weight(f.0 as usize, weight));
        }
        let mut seen = Vec::new();
        out.retain(|f| !seen.contains(f) && {
            seen.push(*f);
            true
        });
        out
    }
    fn has_glyph(&mut self, font: FontId, c: char) -> bool {
        if self.late == Some(font.0) {
            if !is_late(c) {
                return false;
            }
            self.late = None;
            self.plans.retain(|k, _| k.0 != font.0);
            if let Ok(data) = Bytes::map(LATE) {
                let f = &mut self.faces[font.0 as usize];
                f.data = data;
                if let Ok(r) = open(&f.data) {
                    f.shaper = Arc::new(harfrust::ShaperData::new(&r));
                }
            }
        }
        open(&self.faces[font.0 as usize].data).is_ok_and(|r| r.charmap().map(c).is_some())
    }
    fn metrics(&mut self, font: FontId, size: f32) -> FontMetrics {
        let f = &self.faces[font.0 as usize];
        let Ok(r) = open(&f.data) else { return FontMetrics::default() };
        let m = r.metrics(Size::new(size), &f.location);
        let scale = size / m.units_per_em as f32;
        let (avg, max) = match r.os2() {
            Ok(o) => (o.x_avg_char_width() as f32 * scale, r.head().map_or(0.0, |h| (h.x_max() - h.x_min()) as f32 * scale)),
            Err(_) => (size / 2.0, size),
        };
        FontMetrics {
            ascent: m.ascent.round(),
            descent: (-m.descent).round(),
            line_gap: m.leading,
            x_height: m.x_height.unwrap_or(size / 2.0),
            avg_width: avg,
            max_width: max,
        }
    }
    fn shape(&mut self, font: FontId, size: f32, text: &str) -> Vec<Glyph> {
        let f = &self.faces[font.0 as usize];
        let Ok(r) = open(&f.data) else { return vec![] };
        let shaper = f.shaper.shaper(&r).instance(f.instance.as_ref()).build();
        let scale = size / shaper.units_per_em() as f32;
        let mut buffer = harfrust::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.set_direction(harfrust::Direction::LeftToRight);
        buffer.guess_segment_properties();
        let script = buffer.script();
        let plan = self.plans.entry((font.0, script)).or_insert_with(|| harfrust::ShapePlan::new(&shaper, harfrust::Direction::LeftToRight, Some(script), None, &[]));
        let shaped = shaper.shape_with_plan(plan, buffer, &[]);
        let place = |(info, pos): (&harfrust::GlyphInfo, &harfrust::GlyphPosition)| Glyph {
            id: info.glyph_id,
            start: info.cluster,
            advance: pos.x_advance as f32 * scale,
            dx: pos.x_offset as f32 * scale,
            dy: pos.y_offset as f32 * scale,
        };
        shaped.glyph_infos().iter().zip(shaped.glyph_positions()).map(place).collect()
    }
    fn outline(&mut self, font: FontId, size: f32, glyph: u32) -> Option<Vec<Seg>> {
        let f = self.faces.get(font.0 as usize)?;
        let r = open(&f.data).ok()?;
        let mut pen = Pen(vec![]);
        r.outline_glyphs().get(GlyphId::new(glyph))?.draw(DrawSettings::unhinted(Size::new(size), &f.location), &mut pen).ok()?;
        Some(pen.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_fonts_with_late_ideographs() {
        if !std::path::Path::new(LATE).exists() {
            return;
        }
        let mut f = FileFonts::new().with_system();
        let list = f.select(&["sans-serif".into()], 400, false);
        let last = *list.last().unwrap();
        assert!(f.has_glyph(list[0], 'Ж') && !f.has_glyph(last, 'Ж'));
        assert!(f.faces[last.0 as usize].data.is_empty(), "без иероглифов файл не читается");
        assert!(!f.has_glyph(last, '🚀') && f.faces[last.0 as usize].data.is_empty(), "эмодзи в нём не ищут");
        assert!(f.has_glyph(last, '漢'));
        let g = f.shape(last, 16.0, "漢");
        assert!(g[0].id > 0 && (g[0].advance - 16.0).abs() < 1.0);
        // Жирный текст получает свою копию переменного шрифта.
        let bold = f.select(&["sans-serif".into()], 700, false)[0];
        let wide = |f: &mut FileFonts, id| f.shape(id, 16.0, "ширина").iter().map(|g| g.advance).sum::<f32>();
        let (a, b) = (wide(&mut f, list[0]), wide(&mut f, bold));
        assert!(bold != list[0] && a != b, "{bold:?} {:?} {a} {b}", list[0]);
    }
}

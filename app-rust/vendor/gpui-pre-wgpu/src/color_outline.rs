//! Color emoji in COLR version 1, the format of the system emoji font since Android 13.
//! swash draws only version 0 and bitmaps.
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    color::{Brush, ColorPainter, ColorPalettes, ColorStop, CompositeMode, Extend, Transform as FontTransform},
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
    raw::types::BoundingBox,
};
use swash::{
    scale::image::{Content, Image},
    zeno::Placement,
};
use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint,
    Point, RadialGradient, Rect, Shader, SpreadMode, Transform,
};

/// Larger pictures are a mistake in the font.
const MAX_SIDE: f32 = 2048.0;

/// Draws a glyph with straight RGBA pixels, or `None` if it is not a COLR version 1 glyph.
pub(crate) fn render(data: &[u8], glyph: u32, pixels_per_em: f32) -> Option<Image> {
    let font = FontRef::from_index(data, 0).ok()?;
    let glyph = font.color_glyphs().get_with_format(GlyphId::new(glyph), skrifa::color::ColorGlyphFormat::ColrV1)?;
    let metrics = font.metrics(Size::unscaled(), LocationRef::default());
    let scale = pixels_per_em / f32::from(metrics.units_per_em);
    let area = glyph.bounding_box(LocationRef::default(), Size::unscaled()).or(metrics.bounds)?;

    let (left, top) = ((area.x_min * scale).floor(), (area.y_max * scale).ceil());
    let (right, bottom) = ((area.x_max * scale).ceil(), (area.y_min * scale).floor());
    let (width, height) = (right - left, top - bottom);
    if !(1.0..=MAX_SIDE).contains(&width) || !(1.0..=MAX_SIDE).contains(&height) {
        return None;
    }

    let mut painter = Painter {
        palette: ColorPalettes::new(&font).get(0)?.colors().iter().map(|c| [c.red, c.green, c.blue, c.alpha]).collect(),
        font: &font,
        transforms: vec![Transform::from_row(scale, 0.0, 0.0, -scale, -left, top)],
        clips: Vec::new(),
        layers: vec![Pixmap::new(width as u32, height as u32)?],
    };
    glyph.paint(LocationRef::default(), &mut painter).ok()?;
    let picture = painter.layers.into_iter().next()?;

    let mut image = Image::new();
    image.content = Content::Color;
    image.placement = Placement { left: left as i32, top: top as i32, width: width as u32, height: height as u32 };
    image.data = picture
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let c = pixel.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Some(image)
}

struct Painter<'a> {
    font: &'a FontRef<'a>,
    palette: Vec<[u8; 4]>,
    /// From the units of the font to pixels, each includes the ones before.
    transforms: Vec<Transform>,
    /// Each includes the ones before.
    clips: Vec<Mask>,
    layers: Vec<Pixmap>,
}

impl Painter<'_> {
    fn transform(&self) -> Transform {
        self.transforms.last().copied().unwrap_or_default()
    }

    fn color(&self, index: u16, alpha: f32) -> Color {
        // An unknown index means the color of the text, which emoji do not use.
        let [r, g, b, a] = self.palette.get(usize::from(index)).copied().unwrap_or([128, 128, 128, 255]);
        let mut color = Color::from_rgba8(r, g, b, a);
        color.apply_opacity(alpha.clamp(0.0, 1.0));
        color
    }

    fn outline(&self, glyph: GlyphId) -> Option<Path> {
        let mut pen = Pen(PathBuilder::new());
        let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
        self.font.outline_glyphs().get(glyph)?.draw(settings, &mut pen).ok()?;
        pen.0.finish()
    }

    fn push_clip(&mut self, path: Option<Path>) {
        let transform = self.transform();
        let layer = &self.layers[0];
        let Some(mut mask) = self.clips.last().cloned().or_else(|| {
            let mut all = Mask::new(layer.width(), layer.height())?;
            all.data_mut().fill(255);
            Some(all)
        }) else {
            return;
        };
        match path {
            Some(path) => mask.intersect_path(&path, FillRule::Winding, true, transform),
            None => mask.clear(),
        }
        self.clips.push(mask);
    }

    /// `transform` goes from the units of the brush to those of the path it fills.
    fn paint(&self, brush: Brush<'_>, transform: Transform) -> Option<Paint<'static>> {
        let point = |p: skrifa::raw::types::Point<f32>| Point::from_xy(p.x, p.y);
        let shader = match brush {
            Brush::Solid { palette_index, alpha } => Shader::SolidColor(self.color(palette_index, alpha)),
            Brush::LinearGradient { p0, p1, color_stops, extend } => {
                let stops = self.stops(color_stops, |at| at);
                LinearGradient::new(point(p0), point(p1), stops, spread(extend), transform)
                    .or_else(|| self.last_color(color_stops))?
            }
            Brush::RadialGradient { c0, r0, c1, r1, color_stops, extend } => {
                self.radial(point(c0), r0, point(c1), r1, color_stops, extend, transform)
                    .or_else(|| self.last_color(color_stops))?
            }
            // tiny-skia has none, and neither has the emoji font of Android.
            Brush::SweepGradient { color_stops, .. } => self.last_color(&color_stops[..color_stops.len().div_ceil(2)])?,
        };
        Some(Paint { shader, anti_alias: true, ..Paint::default() })
    }

    fn stops(&self, stops: &[ColorStop], place: impl Fn(f32) -> f32) -> Vec<GradientStop> {
        stops.iter().map(|s| GradientStop::new(place(s.offset), self.color(s.palette_index, s.alpha))).collect()
    }

    fn last_color(&self, stops: &[ColorStop]) -> Option<Shader<'static>> {
        stops.last().map(|s| Shader::SolidColor(self.color(s.palette_index, s.alpha)))
    }

    /// tiny-skia starts every gradient at a point, so continue the smaller circle down to one.
    #[allow(clippy::too_many_arguments)]
    fn radial(
        &self, mut c0: Point, mut r0: f32, mut c1: Point, mut r1: f32, stops: &[ColorStop], extend: Extend,
        transform: Transform,
    ) -> Option<Shader<'static>> {
        let turned = r1 < r0;
        if turned {
            (c0, r0, c1, r1) = (c1, r1, c0, r0);
        }
        if r1 - r0 <= f32::EPSILON {
            return None;
        }
        let start = -r0 / (r1 - r0);
        let focus = Point::from_xy(c0.x + start * (c1.x - c0.x), c0.y + start * (c1.y - c0.y));
        let place = |at: f32| ((if turned { 1.0 - at } else { at }) - start) / (1.0 - start);
        let mut stops = self.stops(stops, place);
        if turned {
            stops.reverse();
        }
        RadialGradient::new(focus, c1, r1, stops, spread(extend), transform)
    }
}

impl ColorPainter for Painter<'_> {
    fn push_transform(&mut self, transform: FontTransform) {
        self.transforms.push(self.transform().pre_concat(matrix(transform)));
    }

    fn pop_transform(&mut self) {
        self.transforms.pop();
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let path = self.outline(glyph);
        self.push_clip(path);
    }

    fn push_clip_box(&mut self, area: BoundingBox<f32>) {
        let rect = Rect::from_ltrb(area.x_min, area.y_min, area.x_max, area.y_max);
        self.push_clip(rect.map(PathBuilder::from_rect));
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let Some(paint) = self.paint(brush, self.transform()) else { return };
        let Some(layer) = self.layers.last_mut() else { return };
        if let Some(all) = Rect::from_xywh(0.0, 0.0, layer.width() as f32, layer.height() as f32) {
            layer.fill_rect(all, &paint, Transform::identity(), self.clips.last());
        }
    }

    fn fill_glyph(&mut self, glyph: GlyphId, brush_transform: Option<FontTransform>, brush: Brush<'_>) {
        let transform = self.transform();
        let brush_transform = brush_transform.map(matrix).unwrap_or_default();
        let (Some(path), Some(paint)) = (self.outline(glyph), self.paint(brush, brush_transform)) else { return };
        if let Some(layer) = self.layers.last_mut() {
            layer.fill_path(&path, &paint, FillRule::Winding, transform, self.clips.last());
        }
    }

    fn push_layer(&mut self, _mode: CompositeMode) {
        let (width, height) = (self.layers[0].width(), self.layers[0].height());
        self.layers.extend(Pixmap::new(width, height));
    }

    fn pop_layer_with_mode(&mut self, mode: CompositeMode) {
        if self.layers.len() < 2 {
            return;
        }
        let (Some(top), Some(below)) = (self.layers.pop(), self.layers.last_mut()) else { return };
        let paint = PixmapPaint { blend_mode: blend(mode), ..PixmapPaint::default() };
        below.draw_pixmap(0, 0, top.as_ref(), &paint, Transform::identity(), self.clips.last());
    }
}

struct Pen(PathBuilder);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to(cx, cy, x, y);
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.cubic_to(ax, ay, bx, by, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

fn matrix(t: FontTransform) -> Transform {
    Transform::from_row(t.xx, t.yx, t.xy, t.yy, t.dx, t.dy)
}

fn spread(extend: Extend) -> SpreadMode {
    match extend {
        Extend::Repeat => SpreadMode::Repeat,
        Extend::Reflect => SpreadMode::Reflect,
        _ => SpreadMode::Pad,
    }
}

fn blend(mode: CompositeMode) -> BlendMode {
    match mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Src => BlendMode::Source,
        CompositeMode::Dest => BlendMode::Destination,
        CompositeMode::DestOver => BlendMode::DestinationOver,
        CompositeMode::SrcIn => BlendMode::SourceIn,
        CompositeMode::DestIn => BlendMode::DestinationIn,
        CompositeMode::SrcOut => BlendMode::SourceOut,
        CompositeMode::DestOut => BlendMode::DestinationOut,
        CompositeMode::SrcAtop => BlendMode::SourceAtop,
        CompositeMode::DestAtop => BlendMode::DestinationAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::HslHue => BlendMode::Hue,
        CompositeMode::HslSaturation => BlendMode::Saturation,
        CompositeMode::HslColor => BlendMode::Color,
        CompositeMode::HslLuminosity => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}

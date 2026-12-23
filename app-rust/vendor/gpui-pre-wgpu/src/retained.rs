//! Per-renderer caches. Keys compare typed inputs, never pointers, hashes or struct padding.
use super::*;
use gpui::{AtlasTile, BorderStyle, Corners, Edges, Hsla, PaddedBool32, TransformationMatrix};
use std::sync::OnceLock;

type Rect = Bounds<ScaledPixels>;

#[cfg(test)]
thread_local! {
    /// Draw everything the plain way, for comparison.
    pub static NAIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How the last frame was drawn.
    pub static LAST: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
}

pub(super) fn enabled() -> bool {
    #[cfg(test)]
    if NAIVE.get() {
        return false;
    }
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| gfx_conf("retained").as_deref() != Some("0"))
}

#[derive(PartialEq)]
pub(super) struct Icon {
    bounds: Rect,
    order: u32,
    color: Background,
    vertices: Vec<(Point<ScaledPixels>, Point<f32>)>,
}

fn icon(p: &Path<ScaledPixels>) -> Icon {
    Icon {
        bounds: p.clipped_bounds(),
        order: p.order,
        color: p.color,
        vertices: p
            .vertices
            .iter()
            .map(|v| (v.xy_position, v.st_position))
            .collect(),
    }
}

// Reuse the screen-space path texture as a sparse atlas. Rasterize all groups
// before the first main pass only when their sampling footprints are disjoint.
// Different-order groups use a union sprite, so include its empty space too.
pub(super) fn icons(scene: &Scene, packed: bool) -> Option<Vec<Icon>> {
    if !enabled()
        || scene.paths.is_empty()
        || scene.paths.len() > 128
        || scene.paths.iter().map(|p| p.vertices.len()).sum::<usize>() > 32768
        || scene.paths.iter().any(|p| p.vertices.is_empty())
    {
        return None;
    }
    if packed {
        return Some(scene.paths.iter().map(icon).collect());
    }
    let mut occupied: Vec<Rect> = Vec::new();
    for batch in scene.batches() {
        let PrimitiveBatch::Paths(range) = batch else {
            continue;
        };
        let mut paths = scene.paths[range].iter();
        let mut area = paths.next()?.clipped_bounds();
        for path in paths {
            area = area.union(&path.clipped_bounds());
        }
        // One extra texel on both sides for filtering and MSAA coverage.
        let padded = area.dilate(ScaledPixels(1.));
        if occupied.iter().any(|r| r.intersects(&padded)) {
            return None;
        }
        occupied.push(padded);
    }
    Some(scene.paths.iter().map(icon).collect())
}

fn solid_rect(q: &gpui::Quad) -> Option<(Rect, f32)> {
    if quad_kind(q) != QuadKind::Plain {
        return None;
    }
    Some((
        q.bounds.intersect(&q.content_mask.bounds),
        q.background.as_solid()?.a,
    ))
}

fn covers(outer: Rect, inner: Rect) -> bool {
    outer.origin.x <= inner.origin.x
        && outer.origin.y <= inner.origin.y
        && outer.right() >= inner.right()
        && outer.bottom() >= inner.bottom()
}

// Walk painter order backwards. An individual opaque, square-cornered fill
// must cover the entire clipped primitive. Never infer opacity from a group.
pub(super) fn batches(
    scene: &Scene,
    viewport: [f32; 2],
    can_retain: bool,
) -> (Vec<PrimitiveBatch>, Vec<PrimitiveBatch>) {
    use PrimitiveBatch::*;
    let mut draws: Vec<_> = scene.batches().collect();
    if !enabled() {
        return (draws, Vec::new());
    }
    let mut visible = Vec::with_capacity(draws.len());
    let mut covers_list: Vec<Rect> = Vec::new();
    let screen = Bounds {
        origin: Point::default(),
        size: Size {
            width: ScaledPixels(viewport[0]),
            height: ScaledPixels(viewport[1]),
        },
    };
    let mut split = None;
    for batch in draws.drain(..).rev() {
        // Keep consecutive visible instances together, including in sprite batches.
        macro_rules! runs {
            ($range:expr, $bounds:expr, $make:expr) => {{
                let range = $range;
                let mut end = range.end;
                for i in range.clone().rev() {
                    let clip: Option<Rect> = ($bounds)(i);
                    if clip.is_some_and(|r| covers_list.iter().any(|c| covers(*c, r))) {
                        if i + 1 < end {
                            visible.push(($make)(i + 1..end));
                        }
                        end = i;
                    }
                }
                if range.start < end {
                    visible.push(($make)(range.start..end));
                }
            }};
        }
        match batch {
            Quads(range) => {
                let mut end = range.end;
                for i in range.clone().rev() {
                    let q = &scene.quads[i];
                    let clip = q.bounds.intersect(&q.content_mask.bounds);
                    if i != 0 && covers_list.iter().any(|c| covers(*c, clip)) {
                        if i + 1 < end {
                            visible.push(Quads(i + 1..end));
                        }
                        end = i;
                        continue;
                    }
                    if let Some((r, alpha)) = solid_rect(q) {
                        if can_retain && i != 0 && alpha > 0. && alpha < 1. && covers(r, screen) {
                            // A full-screen scrim separates the stable base from the overlay.
                            visible.push(Quads(i..end));
                            split = Some(visible.len());
                            end = i;
                        }
                        if alpha == 1.
                            && covers_list.len() < 16
                            && r.size.width.0 >= 8.
                            && r.size.height.0 >= 8.
                        {
                            // Round inward to avoid fractional mask-edge ambiguity.
                            let inner = r.dilate(ScaledPixels(-1.));
                            covers_list.push(inner);
                            if covers(r, screen) {
                                covers_list.push(screen);
                            }
                        }
                    }
                }
                if range.start < end {
                    visible.push(Quads(range.start..end));
                }
            }
            MonochromeSprites { texture_id, range } => runs!(
                range,
                |i: usize| {
                    let s = &scene.monochrome_sprites[i];
                    (s.transformation == TransformationMatrix::unit())
                        .then(|| s.bounds.intersect(&s.content_mask.bounds))
                },
                |range| MonochromeSprites { texture_id, range }
            ),
            SubpixelSprites { texture_id, range } => runs!(
                range,
                |i: usize| {
                    let s = &scene.subpixel_sprites[i];
                    (s.transformation == TransformationMatrix::unit())
                        .then(|| s.bounds.intersect(&s.content_mask.bounds))
                },
                |range| SubpixelSprites { texture_id, range }
            ),
            PolychromeSprites { texture_id, range } => runs!(
                range,
                |i: usize| {
                    let s = &scene.polychrome_sprites[i];
                    Some(s.bounds.intersect(&s.content_mask.bounds))
                },
                |range| PolychromeSprites { texture_id, range }
            ),
            Underlines(range) => runs!(
                range,
                |i: usize| {
                    let u = &scene.underlines[i];
                    Some(u.bounds.intersect(&u.content_mask.bounds))
                },
                Underlines
            ),
            other => visible.push(other),
        }
    }
    visible.reverse();
    let overlay = visible.split_off(visible.len() - split.unwrap_or(0));
    (visible, overlay)
}

#[derive(PartialEq)]
enum Paint {
    Quad(
        Background,
        Hsla,
        Corners<ScaledPixels>,
        Edges<ScaledPixels>,
        BorderStyle,
    ),
    Glyph(AtlasTile, Hsla, bool),
    Image(AtlasTile, PaddedBool32, f32, Corners<ScaledPixels>),
    Line(Hsla, ScaledPixels, PaddedBool32),
    Path(Icon),
}

#[derive(PartialEq)]
struct Item {
    bounds: Rect,
    mask: Rect,
    paint: Paint,
}

pub(super) struct Snapshot {
    items: Vec<Item>,
    pub(super) size: [u32; 2],
    epoch: u64,
    bgr: bool,
    premultiplied: bool,
}

pub(super) fn snapshot(
    scene: &Scene,
    draws: &[PrimitiveBatch],
    size: [u32; 2],
    epoch: u64,
    bgr: bool,
    premultiplied: bool,
) -> Option<Snapshot> {
    use PrimitiveBatch::*;
    // Bound the CPU history as well. Large scenes use direct rendering.
    if scene.quads.len()
        + scene.monochrome_sprites.len()
        + scene.subpixel_sprites.len()
        + scene.polychrome_sprites.len()
        + scene.paths.len()
        + scene.underlines.len()
        > 8192
    {
        return None;
    }
    let mut items = Vec::new();
    for batch in draws {
        match batch {
            Quads(range) => {
                for q in &scene.quads[range.clone()] {
                    items.push(Item {
                        bounds: q.bounds,
                        mask: q.content_mask.bounds,
                        paint: Paint::Quad(
                            q.background,
                            q.border_color,
                            q.corner_radii,
                            q.border_widths,
                            q.border_style,
                        ),
                    });
                }
            }
            Paths(range) => {
                for p in &scene.paths[range.clone()] {
                    items.push(Item {
                        bounds: p.bounds,
                        mask: p.content_mask.bounds,
                        paint: Paint::Path(icon(p)),
                    });
                }
            }
            MonochromeSprites { range, .. } => {
                for s in &scene.monochrome_sprites[range.clone()] {
                    if s.transformation != TransformationMatrix::unit() {
                        return None;
                    }
                    items.push(Item {
                        bounds: s.bounds,
                        mask: s.content_mask.bounds,
                        paint: Paint::Glyph(s.tile, s.color, false),
                    });
                }
            }
            SubpixelSprites { range, .. } => {
                for s in &scene.subpixel_sprites[range.clone()] {
                    if s.transformation != TransformationMatrix::unit() {
                        return None;
                    }
                    items.push(Item {
                        bounds: s.bounds,
                        mask: s.content_mask.bounds,
                        paint: Paint::Glyph(s.tile, s.color, true),
                    });
                }
            }
            PolychromeSprites { range, .. } => {
                for s in &scene.polychrome_sprites[range.clone()] {
                    items.push(Item {
                        bounds: s.bounds,
                        mask: s.content_mask.bounds,
                        paint: Paint::Image(s.tile, s.grayscale, s.opacity, s.corner_radii),
                    });
                }
            }
            Underlines(range) => {
                for u in &scene.underlines[range.clone()] {
                    items.push(Item {
                        bounds: u.bounds,
                        mask: u.content_mask.bounds,
                        paint: Paint::Line(u.color, u.thickness, u.wavy),
                    });
                }
            }
            Shadows(_) | Surfaces(_) => return None,
        }
    }
    Some(Snapshot {
        items,
        size,
        epoch,
        bgr,
        premultiplied,
    })
}

#[derive(Default)]
pub(super) struct Cache {
    pub icons: Option<Vec<Icon>>,
    pub previous: Option<Snapshot>,
    pub layer: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    /// Consecutive frames that changed only a part of the screen.
    pub calm_frames: u8,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Damage {
    Full,
    Unchanged,
    Rect([u32; 4]),
}

impl Snapshot {
    pub(super) fn damage(&self, old: Option<&Self>) -> Damage {
        let Some(old) = old else { return Damage::Full };
        if self.size != old.size
            || self.epoch != old.epoch
            || self.bgr != old.bgr
            || self.premultiplied != old.premultiplied
        {
            return Damage::Full;
        }
        let a = &self.items;
        let b = &old.items;
        let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        if start == a.len() && start == b.len() {
            return Damage::Unchanged;
        }
        if start == 0 {
            return Damage::Full;
        }
        let tail = a[start..]
            .iter()
            .rev()
            .zip(b[start..].iter().rev())
            .take_while(|(x, y)| x == y)
            .count();
        let mut dirty: Option<Rect> = None;
        for item in a[start..a.len() - tail]
            .iter()
            .chain(&b[start..b.len() - tail])
        {
            if matches!(item.paint, Paint::Path(_)) {
                return Damage::Full;
            }
            let r = item.bounds.intersect(&item.mask);
            dirty = Some(dirty.map_or(r, |d| d.union(&r)));
        }
        let Some(r) = dirty else {
            return Damage::Full;
        };
        let [w, h] = self.size;
        let x = ((r.origin.x.0.floor() - 1.) as u32).min(w);
        let y = ((r.origin.y.0.floor() - 1.) as u32).min(h);
        let width = ((r.right().0.ceil() + 1.) as u32).min(w).saturating_sub(x);
        let height = ((r.bottom().0.ceil() + 1.) as u32).min(h).saturating_sub(y);
        if width == 0 || height == 0 {
            Damage::Unchanged
        } else if u64::from(width) * u64::from(height) * 2 >= u64::from(w) * u64::from(h) {
            Damage::Full
        } else {
            Damage::Rect([x, y, width, height])
        }
    }
}

// Keep large fills on the plain pipeline. Small flat rectangles next to a
// uniform border can use that pipeline's exact flat branch in a single draw.
pub(super) fn quad_run(quads: &[gpui::Quad], start: usize, limit: usize) -> (QuadKind, usize) {
    let first = quad_kind(&quads[start]);
    let mut end = start + 1;
    let small = |q: &gpui::Quad| q.bounds.size.width.0 * q.bounds.size.height.0 <= 4096.;
    let mut mixed = false;
    let mut kind = first;
    if enabled()
        && (first == QuadKind::Uniform || (first == QuadKind::Plain && small(&quads[start])))
    {
        while end < limit {
            let next = quad_kind(&quads[end]);
            match next {
                QuadKind::Uniform => kind = QuadKind::Uniform,
                QuadKind::Plain if small(&quads[end]) => (),
                _ => break,
            }
            mixed |= next != first;
            end += 1;
        }
    }
    if mixed {
        log::trace!(target:"gpui_retained","mixed quad run");
    }
    while end < limit && quad_kind(&quads[end]) == kind {
        end += 1;
    }
    (kind, end)
}

// Shelf-pack compact solid paths. Reserve a transparent gutter, and move
// vertices only by even integer pixels to preserve the 2x2 derivative grid.
// A batch rendered with a union sprite must move as a unit.
pub(super) fn pack(
    scene: &Scene,
    screen: Size<DevicePixels>,
) -> Option<(Size<DevicePixels>, Vec<[f32; 2]>)> {
    let paths = &scene.paths;
    if !enabled()
        || paths.is_empty()
        || paths.len() > 128
        || render_scale() != 1.
        || paths.iter().map(|p| p.vertices.len()).sum::<usize>() > 32768
        || paths
            .iter()
            .any(|p| p.vertices.is_empty() || p.color.as_solid().is_none())
    {
        return None;
    }
    let mut tiles = Vec::new();
    for batch in scene.batches() {
        let PrimitiveBatch::Paths(range) = batch else {
            continue;
        };
        let group = &paths[range.clone()];
        if group.first()?.order == group.last()?.order {
            for i in range.clone() {
                let r = paths[i].clipped_bounds();
                if paths[range.start..i]
                    .iter()
                    .any(|p| p.clipped_bounds().dilate(ScaledPixels(2.)).intersects(&r))
                {
                    return None;
                }
                tiles.push((i..i + 1, r));
            }
        } else {
            let area = group
                .iter()
                .map(|p| p.clipped_bounds())
                .reduce(|a, b| a.union(&b))?;
            tiles.push((range, area));
        }
    }
    let mut offsets = vec![[0.; 2]; paths.len()];
    let (mut x, mut y, mut row, mut width) = (0u32, 0u32, 0u32, 0u32);
    for (range, r) in tiles {
        if r.origin.x.0 < 0.
            || r.origin.y.0 < 0.
            || r.right().0 > screen.width.0 as f32
            || r.bottom().0 > screen.height.0 as f32
            || r.is_empty()
        {
            return None;
        }
        let left = (r.origin.x.0 * 0.5).floor() * 2.;
        let top = (r.origin.y.0 * 0.5).floor() * 2.;
        let w = ((r.right().0 - left).ceil() as u32 + 4).next_multiple_of(2);
        let h = ((r.bottom().0 - top).ceil() as u32 + 4).next_multiple_of(2);
        if w > 512 || h > 512 {
            return None;
        }
        if x + w > 512 {
            y += row;
            row = 0;
            x = 0;
        }
        if y + h > 512 {
            return None;
        }
        offsets[range].fill([x as f32 + 2. - left, y as f32 + 2. - top]);
        x += w;
        width = width.max(x);
        row = row.max(h);
    }
    let width = width.next_power_of_two();
    let height = (y + row).next_power_of_two();
    if width * height >= (screen.width.0 as u32) * (screen.height.0 as u32) {
        return None;
    }
    Some((
        Size {
            width: DevicePixels(width as i32),
            height: DevicePixels(height as i32),
        },
        offsets,
    ))
}

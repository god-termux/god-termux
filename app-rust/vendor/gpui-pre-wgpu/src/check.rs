//! Compares the fast paths (retained layer, culling, short shaders, packed icons) with plain drawing.
use super::*;
use core::prelude::v1::test;
use gpui::{
    AtlasKey, AtlasTile, BorderStyle, ContentMask, Corners, Edges, Hsla, ImageId, MonochromeSprite,
    PlatformAtlas, PlatformHeadlessRenderer, PolychromeSprite, Primitive, Quad, RenderImageParams,
    TransformationMatrix, Underline, black, hsla, point, px, size, transparent_black, white,
};
use std::borrow::Cow;

type Rect = Bounds<ScaledPixels>;
const WIDTH: i32 = 200;
const HEIGHT: i32 = 160;

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as u32) % limit
    }
    fn part(&mut self) -> f32 {
        self.below(1000) as f32 / 1000.
    }
    fn color(&mut self) -> Hsla {
        hsla(self.part(), self.part(), self.part(), [1., 1., 0.5, 0.][self.below(4) as usize])
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Bounds { origin: point(x.into(), y.into()), size: size(width.into(), height.into()) }
}

fn screen() -> Rect {
    rect(0., 0., WIDTH as f32, HEIGHT as f32)
}

fn quad(bounds: Rect, color: Hsla) -> Quad {
    Quad {
        order: 0,
        border_style: BorderStyle::Solid,
        bounds,
        content_mask: ContentMask { bounds: rect(0., 0., 4096., 4096.) },
        background: color.into(),
        border_color: transparent_black(),
        corner_radii: Corners::default(),
        border_widths: Edges::default(),
    }
}

fn outline(bounds: Rect, color: Hsla, width: f32, radius: f32) -> Quad {
    let (w, r) = (width.into(), radius.into());
    Quad {
        border_color: color,
        border_widths: Edges { top: w, right: w, bottom: w, left: w },
        corner_radii: Corners { top_left: r, top_right: r, bottom_right: r, bottom_left: r },
        ..quad(bounds, transparent_black())
    }
}

fn line(bounds: Rect, color: Hsla, thickness: f32, wavy: bool) -> Underline {
    let content_mask = ContentMask { bounds: screen() };
    Underline { order: 0, pad: 0, bounds, content_mask, color, thickness: thickness.into(), wavy: wavy.into() }
}

fn glyph(tile: AtlasTile, bounds: Rect, content_mask: ContentMask<ScaledPixels>, color: Hsla) -> MonochromeSprite {
    MonochromeSprite { order: 0, pad: 0, tile, bounds, content_mask, color, transformation: TransformationMatrix::unit() }
}

fn any_primitive(random: &mut Random, fractions: bool, image: AtlasTile, letter: AtlasTile) -> Primitive {
    let mut number = |from: i32, count: u32| {
        let shift = if fractions { random.below(4) as f32 / 4. } else { 0. };
        (from + random.below(count) as i32) as f32 + shift
    };
    let bounds = rect(number(-10, 180), number(-10, 140), number(4, 80), number(4, 60));
    let mask = rect(number(0, 100), number(0, 80), 60., 50.);
    let bounds_mask = ContentMask { bounds: if random.below(3) == 0 { mask } else { screen() } };
    let (x, y) = (bounds.origin.x.0, bounds.origin.y.0);
    match random.below(10) {
        0..=5 => {
            let radius = [0., 0., 3., 8., 12.5][random.below(5) as usize];
            let radius = f32::min(radius, bounds.size.width.0.min(bounds.size.height.0) / 2.);
            let width = [0., 0., 1., 2.5][random.below(4) as usize];
            let mut quad = outline(bounds, random.color(), width, radius);
            quad.background = random.color().into();
            quad.content_mask = bounds_mask;
            quad.into()
        }
        6 => {
            let mut line = line(rect(x, y, bounds.size.width.0, 6.), random.color(), 2., random.below(2) == 0);
            line.content_mask = bounds_mask;
            line.into()
        }
        7 => PolychromeSprite {
            order: 0,
            pad: 0,
            tile: image,
            grayscale: false.into(),
            opacity: 1.,
            bounds: rect(x, y, 32., 32.),
            content_mask: bounds_mask,
            corner_radii: Corners::default(),
        }
        .into(),
        8 => glyph(letter, rect(x.floor(), y.floor(), 16., 16.), bounds_mask, random.color()).into(),
        _ => {
            let mut path = Path::new(point(px(x), px(y)));
            path.line_to(point(px(x + 30.), px(y + 5.)));
            path.curve_to(point(px(x + 10.), px(y + 25.)), point(px(x + 34.), px(y + 30.)));
            let mask = bounds_mask.bounds;
            path.content_mask.bounds = Bounds {
                origin: point(px(mask.origin.x.0), px(mask.origin.y.0)),
                size: size(px(mask.size.width.0), px(mask.size.height.0)),
            };
            path.color = random.color().into();
            path.scale(1.).into()
        }
    }
}

fn scene(background: Hsla, primitives: impl IntoIterator<Item = Primitive>) -> Scene {
    let mut scene = Scene::default();
    scene.insert_primitive(quad(screen(), background));
    for primitive in primitives {
        scene.insert_primitive(primitive);
    }
    scene.finish();
    scene
}

struct Renderer {
    inner: WgpuHeadlessRenderer,
    naive: bool,
}

impl Renderer {
    fn new(naive: bool) -> Self {
        retained::NAIVE.set(naive);
        let inner = WgpuHeadlessRenderer::new().unwrap();
        retained::NAIVE.set(false);
        Self { inner, naive }
    }

    fn picture(&mut self, scene: &Scene) -> image::RgbaImage {
        retained::NAIVE.set(self.naive);
        let picture = self.inner.render_scene_to_image(scene, size(DevicePixels(WIDTH), DevicePixels(HEIGHT)));
        retained::NAIVE.set(false);
        picture.unwrap()
    }

    /// An image, and its red channel as a letter.
    fn tiles(&self) -> (AtlasTile, AtlasTile) {
        let side = size(DevicePixels(32), DevicePixels(32));
        let pixels: Vec<u8> = (0..32 * 32u32)
            .flat_map(|i| [(i * 7) as u8, (i * 3) as u8, i as u8, if i % 5 == 0 { 100 } else { 255 }])
            .collect();
        let key = AtlasKey::Image(RenderImageParams { image_id: ImageId(1), frame_index: 0 });
        let mut build = || Ok(Some((side, Cow::Borrowed(&pixels[..]))));
        let image = self.inner.core.atlas.get_or_insert_with(key, &mut build).unwrap().unwrap();
        let mut letter = image;
        letter.bounds.size = size(DevicePixels(16), DevicePixels(16));
        (image, letter)
    }
}

/// Changes random scenes step by step. Returns the most pixels that differed in one frame.
fn compare(fractions: bool) -> usize {
    let (mut fast, mut plain) = (Renderer::new(false), Renderer::new(true));
    let (image, letter) = fast.tiles();
    assert_eq!((image, letter), plain.tiles());
    let mut worst = 0;
    let mut ways = std::collections::BTreeSet::new();
    for seed in 0..60 {
        let mut random = Random(seed * 7919 + 1);
        let new = |random: &mut Random| any_primitive(random, fractions, image, letter);
        let mut items: Vec<Primitive> = (0..5 + random.below(25)).map(|_| new(&mut random)).collect();
        for step in 0..8 {
            match random.below(7) {
                0 | 1 => {}
                2 => drop(items.pop()),
                3 => items.push(new(&mut random)),
                4 => {
                    items.push(quad(screen(), hsla(0., 0., 0., 0.4)).into());
                    items.push(new(&mut random));
                }
                _ if !items.is_empty() => {
                    let i = random.below(items.len() as u32) as usize;
                    items[i] = new(&mut random);
                }
                _ => {}
            }
            let scene = scene(hsla(0.6, 0.3, 0.2, 1.), items.iter().cloned());
            let (a, b) = (fast.picture(&scene), plain.picture(&scene));
            ways.insert(retained::LAST.get());
            let differs = |(a, b): &(&image::Rgba<u8>, &image::Rgba<u8>)| a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > 1);
            let different = a.pixels().zip(b.pixels()).filter(differs).count();
            if different > worst {
                println!("seed {seed}, step {step}, {}: {different} pixels", retained::LAST.get());
                worst = different;
            }
        }
    }
    assert_eq!(ways.len(), 5, "some ways to draw were not checked: {ways:?}");
    worst
}

#[test]
fn fast_paths_match_plain_drawing() {
    assert_eq!(compare(false), 0);
}

#[test]
fn fast_paths_match_plain_drawing_between_pixels() {
    // The edge of a packed icon may differ in a couple of pixels.
    assert!(compare(true) <= 4);
}

#[test]
fn translucent_lines_keep_their_opacity() {
    for naive in [false, true] {
        let half = line(rect(10., 10., 100., 20.), hsla(0., 0., 1., 0.5), 20., false);
        let picture = Renderer::new(naive).picture(&scene(black(), [half.into()]));
        let gray = picture.get_pixel(50, 20).0[0];
        assert!(gray.abs_diff(128) <= 1, "{gray}");
    }
}

/// Halfway between opaque red and transparent blue is half-opaque red, not purple.
#[test]
fn enlarged_images_have_no_colored_fringe() {
    for naive in [false, true] {
        let mut renderer = Renderer::new(naive);
        let side = size(DevicePixels(2), DevicePixels(1));
        let key = AtlasKey::Image(RenderImageParams { image_id: ImageId(7), frame_index: 0 });
        let mut build = || Ok(Some((side, Cow::Borrowed(&[0, 0, 255, 255, 255, 0, 0, 0][..]))));
        let tile = renderer.inner.core.atlas.get_or_insert_with(key, &mut build).unwrap().unwrap();
        for (opacity, expected) in [(1., 128u8), (0.5, 64)] {
            let sprite = PolychromeSprite {
                order: 0,
                pad: 0,
                grayscale: false.into(),
                opacity,
                bounds: rect(0., 0., 160., 80.),
                content_mask: ContentMask { bounds: screen() },
                corner_radii: Corners::default(),
                tile,
            };
            let picture = renderer.picture(&scene(black(), [sprite.into()]));
            let [r, g, b, _] = picture.get_pixel(80, 40).0;
            assert!(r.abs_diff(expected) <= 3 && g <= 1 && b <= 1, "{r} {g} {b} at opacity {opacity}");
        }
    }
}

#[test]
fn outlines_without_fill_have_no_dark_fringe() {
    for naive in [false, true] {
        let mut renderer = Renderer::new(naive);
        for (at, radius, style) in [
            (20., 12., BorderStyle::Solid),
            (20.5, 0., BorderStyle::Solid),
            (20.5, 8., BorderStyle::Dashed),
        ] {
            let mut frame = outline(rect(at, at, 100., 60.), white(), 2., radius);
            frame.border_style = style;
            let picture = renderer.picture(&scene(hsla(0., 0., 0.8, 1.), [frame.into()]));
            let darkest = picture.pixels().map(|p| p.0[0]).min().unwrap();
            assert!(darkest >= 203, "{darkest} at {at}, radius {radius}");
            assert!(picture.pixels().any(|p| p.0[0] > 250), "the outline is missing");
        }
    }
}

#[test]
fn layer_is_built_only_when_it_pays_off() {
    let mut renderer = Renderer::new(false);
    let mut way = |shade: u32, cursor: u32| {
        let card = quad(rect(5., 5., 190., 140.), hsla(shade as f32 / 100., 0.5, 0.5, 1.));
        let cursor = quad(rect(cursor as f32, 150., 4., 8.), white());
        renderer.picture(&scene(black(), [card.into(), cursor.into()]));
        retained::LAST.get()
    };
    for n in 0..5 {
        assert_eq!(way(n, 2 * n), "direct");
        assert_eq!(way(n, 2 * n + 1), "direct", "a lone small update");
    }
    assert_eq!(way(4, 20), "new layer");
    assert_eq!(way(4, 21), "part of layer");
    assert_eq!(way(4, 21), "same layer");
}

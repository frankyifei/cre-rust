use super::*;
use crate::images as super_images;
use crate::images::{blend_pixel_data, downscale_premultiplied, sample_image, sample_image_fixed};
use anyrender::{BoxShadowKind, NonUniformRoundedRect, PaintScene};

fn glyph_mask(len: usize) -> GlyphBitmap {
    Arc::new(Some(GlyphRaster {
        width: 1,
        height: 1,
        left: 0.0,
        top: 0.0,
        data: vec![0u8; len],
    }))
}

/// The `H` glyph in DejaVu Sans Mono has two full-height stems joined by a
/// crossbar, so the ink centroids of its top and bottom halves measure the
/// shear direction independently of hinting and anti-aliasing.
#[test]
fn synthesized_italic_shears_right_in_page_space() {
    let font_path = crate::test_support::font("DejaVuSansMono.ttf");
    let font_path = font_path.to_str().expect("utf-8 font path");
    if !Path::new(font_path).exists() {
        eprintln!("skipping: missing test font {font_path}");
        return;
    }
    let font = peniko::FontData::new(std::fs::read(font_path).expect("read test font").into(), 0);
    let (width, height) = (60u32, 48u32);
    let mut pixmap = Pixmap::new(width, height).expect("pixmap");
    pixmap.fill(tiny_skia::Color::WHITE);
    let mut faces = HashMap::new();
    let mut cache = PaintCache::new();
    let lut = glyph_coverage_lut(1.0);
    let shear = Affine::skew(-14f64.to_radians().tan(), 0.0);
    let style = peniko::Style::Fill(peniko::Fill::NonZero);
    let options = GlyphOptions {
        style: &style,
        embolden: kurbo::Vec2::ZERO,
        pixel_snap: anyrender::GlyphPixelSnap::Hinted,
        hinting: GlyphHinting::AutoFallback,
        anti_alias: true,
    };
    draw_glyphs(
        &mut pixmap,
        &font,
        32.0,
        &[anyrender::Glyph {
            id: 43,
            x: 12.0,
            y: 40.0,
        }],
        &[],
        Affine::IDENTITY,
        Some(shear),
        Color::from_rgba8(0, 0, 0, 255),
        1.0,
        0.0,
        height as f32,
        None,
        &lut,
        &mut faces,
        &mut cache,
        &options,
    );
    let data = pixmap.data();
    let (top_x, top_n, bottom_x, bottom_n) =
        (14..44).fold((0.0, 0u32, 0.0, 0u32), |(tx, tn, bx, bn), y| {
            let row = |y: u32| {
                (8..52).fold((0.0, 0u32), |(sum, n), x| {
                    let alpha = 255 - data[((y * width + x) * 4) as usize];
                    (sum + f64::from(x) * f64::from(alpha), n + u32::from(alpha))
                })
            };
            if y < 24 {
                let (sx, sn) = row(y);
                (tx + sx, tn + sn, bx, bn)
            } else {
                let (sx, sn) = row(y);
                (tx, tn, bx + sx, bn + sn)
            }
        });
    assert!(top_n > 100 && bottom_n > 100, "glyph must be visible");
    let top = top_x / top_n as f64;
    let bottom = bottom_x / bottom_n as f64;
    assert!(
        top > bottom + 1.0,
        "glyph must lean right: top centroid {top:.1}, bottom {bottom:.1}"
    );
}

#[test]
fn the_glyph_cache_evicts_least_recently_used_masks() {
    let mut cache = PaintCache::new();
    // A third of the budget each: any two fit, three do not.
    let size = PaintCache::BUDGET / 3;
    let first = (1usize, 1u16, 4u32, 0u64);
    let second = (2, 2, 4, 0);
    let third = (3, 3, 4, 0);
    cache.insert(first, glyph_mask(size));
    cache.insert(second, glyph_mask(size));
    // A hit on `first` makes `second` the oldest entry.
    assert!(cache.get(&first).is_some());
    cache.insert(third, glyph_mask(size));

    assert!(cache.get(&second).is_none(), "the stale entry goes first");
    assert!(cache.get(&first).is_some());
    assert!(cache.get(&third).is_some());
}

#[test]
fn page_clip_mask_limits_both_axes() {
    let mask = page_clip_mask(10, 10, 2.0, 8.0, 3.0, 7.0).expect("partial clip");
    let data = mask.data();
    let at = |x: usize, y: usize| data[y * 10 + x];
    assert_eq!(at(1, 1), 0);
    assert_eq!(at(2, 3), 255);
    assert_eq!(at(7, 6), 255);
    assert_eq!(at(8, 7), 0);
}

#[test]
fn page_clip_mask_is_none_for_the_full_page() {
    assert!(page_clip_mask(10, 10, 0.0, 10.0, 0.0, 10.0).is_none());
}

#[test]
fn linear_gradient_fill_is_painted() {
    let mut scene = Scene::default();
    let gradient = Gradient::new_linear((0.0, 0.0), (16.0, 0.0)).with_stops([
        (0.0, Color::from_rgba8(0, 0, 0, 255)),
        (1.0, Color::from_rgba8(255, 255, 255, 255)),
    ]);
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Paint::Gradient(&gradient),
        None,
        &kurbo::Rect::new(0.0, 0.0, 16.0, 8.0),
        AntiAliasing::Enabled,
    );
    let (bitmap, _, _) = render_page(
        &scene,
        16,
        8,
        0.0,
        0.0,
        16.0,
        0.0,
        8.0,
        0xffffff,
        1.0,
        GlyphHinting::default(),
        &[],
    );
    assert!(
        bitmap.data[0] < 32,
        "left pixel should be dark, got {}",
        bitmap.data[0]
    );
    assert!(
        bitmap.data[15] > 200,
        "right pixel should be light, got {}",
        bitmap.data[15]
    );
}

#[cfg(feature = "vello-cpu")]
#[test]
fn vello_linear_gradient_fill_is_painted() {
    let mut scene = Scene::default();
    let gradient = Gradient::new_linear((0.0, 0.0), (16.0, 0.0)).with_stops([
        (0.0, Color::from_rgba8(0, 0, 0, 255)),
        (1.0, Color::from_rgba8(255, 255, 255, 255)),
    ]);
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Paint::Gradient(&gradient),
        None,
        &kurbo::Rect::new(0.0, 0.0, 16.0, 8.0),
        AntiAliasing::Enabled,
    );
    let (bitmap, _, _) = render_page_vello(&scene, 16, 8, 0.0, 0.0, 16.0, 0.0, 8.0, 0xffffff);
    assert!(
        bitmap.data[0] < 32,
        "left pixel should be dark, got {}",
        bitmap.data[0]
    );
    assert!(
        bitmap.data[15] > 200,
        "right pixel should be light, got {}",
        bitmap.data[15]
    );
}

use anyrender::filters::{Filter, FilterEffect};
use std::sync::Arc;

fn render_tiny(scene: &Scene, width: u32, height: u32) -> Pixmap {
    let mut cache = PaintCache::new();
    let (rasterizer, _, _) = raster::Rasterizer::new(
        scene,
        width,
        height,
        Affine::IDENTITY,
        0.0,
        height as f32,
        1.0,
        GlyphHinting::default(),
        0xffffff,
        None,
        &mut cache,
    );
    rasterizer.run(scene)
}

fn pixel(pixmap: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
    let index = ((y * pixmap.width() + x) * 4) as usize;
    let data = pixmap.data();
    (
        data[index],
        data[index + 1],
        data[index + 2],
        data[index + 3],
    )
}

#[test]
fn clip_layer_clips_fill() {
    let mut scene = Scene::default();
    scene.push_clip_layer(
        AnyFill::NonZero,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 4.0, 4.0),
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    assert_eq!(pixel(&pixmap, 1, 1), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 8, 8), (255, 255, 255, 255));
}

#[test]
fn layer_opacity_blends_over_background() {
    let mut scene = Scene::default();
    scene.push_layer(
        AnyFill::NonZero,
        peniko::Mix::Normal,
        0.5,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        None,
        None,
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    let (r, g, b, _) = pixel(&pixmap, 5, 5);
    assert!(r > 200, "red should stay strong, got {r}");
    assert!((80..=200).contains(&g), "green should be blended, got {g}");
    assert!((80..=200).contains(&b), "blue should be blended, got {b}");
}

#[test]
fn box_shadow_blurs_outside_the_box() {
    let mut scene = Scene::default();
    scene.draw_box_shadow(
        Affine::IDENTITY,
        &NonUniformRoundedRect::new(kurbo::Rect::new(3.0, 3.0, 13.0, 13.0), Default::default()),
        kurbo::Vec2::ZERO,
        0.0,
        2.0,
        Color::from_rgba8(0, 0, 0, 255),
        // The test looks at the centre of the shadow, so it needs the kind
        // that paints under the box.
        BoxShadowKind::OutsetUnclipped,
    );
    let pixmap = render_tiny(&scene, 16, 16);
    let inside = pixel(&pixmap, 8, 8);
    let outside = pixel(&pixmap, 1, 8);
    assert!(inside.0 < 80, "shadow center should be dark: {inside:?}");
    assert!(
        outside.0 < 250,
        "shadow should spread outside the box: {outside:?}"
    );
    assert!(
        outside.0 > inside.0,
        "shadow should fade away from the box: {outside:?} vs {inside:?}"
    );
    assert!(
        pixel(&pixmap, 15, 15).0 > 240,
        "far corner should stay nearly white: {:?}",
        pixel(&pixmap, 15, 15)
    );
}

#[test]
fn a_small_box_shadow_only_touches_its_region() {
    let mut scene = Scene::default();
    scene.draw_box_shadow(
        Affine::IDENTITY,
        &NonUniformRoundedRect::new(kurbo::Rect::new(50.0, 50.0, 70.0, 70.0), Default::default()),
        kurbo::Vec2::ZERO,
        0.0,
        2.0,
        Color::from_rgba8(0, 0, 0, 255),
        BoxShadowKind::OutsetUnclipped,
    );
    let pixmap = render_tiny(&scene, 120, 120);
    let inside = pixel(&pixmap, 60, 60).0;
    let nearby = pixel(&pixmap, 45, 60).0;
    let far = pixel(&pixmap, 110, 110).0;
    assert!(inside < 80, "shadow center should be dark: {inside}");
    assert!(
        nearby < 250 && nearby > inside,
        "shadow should spread outside the box: {nearby} vs {inside}"
    );
    assert!(
        far > 250,
        "outside the shadow region the page is untouched: {far}"
    );
}

#[test]
fn stroke_width_scales_with_the_transform() {
    let mut scene = Scene::default();
    scene.stroke(
        &kurbo::Stroke::new(2.0),
        Affine::scale(4.0),
        Color::from_rgba8(0, 0, 0, 255),
        None,
        &kurbo::Line::new((0.0, 2.5), (10.0, 2.5)),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 48, 24);
    let dark_rows = (0..24).filter(|y| pixel(&pixmap, 20, *y).0 < 128).count();
    assert!(
        (6..=10).contains(&dark_rows),
        "a 2px stroke scaled 4x should paint ~8 rows, got {dark_rows}"
    );
}

#[test]
fn gradient_stroke_follows_the_transform() {
    let gradient = Gradient::new_linear((0.0, 0.0), (10.0, 0.0)).with_stops([
        (0.0, Color::from_rgba8(0, 0, 0, 255)),
        (1.0, Color::from_rgba8(255, 255, 255, 255)),
    ]);
    let mut scene = Scene::default();
    scene.stroke(
        &kurbo::Stroke::new(2.0),
        Affine::scale(4.0),
        Paint::Gradient(&gradient),
        None,
        &kurbo::Line::new((0.0, 2.5), (10.0, 2.5)),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 48, 24);
    let left = pixel(&pixmap, 2, 10).0;
    let right = pixel(&pixmap, 38, 10).0;
    assert!(
        left < 80,
        "left end of scaled gradient stroke should be dark: {left}"
    );
    assert!(
        right > 200,
        "right end of scaled gradient stroke should be light: {right}"
    );
}

#[test]
fn dashed_stroke_has_gaps() {
    let mut style = kurbo::Stroke::new(2.0);
    style.dash_pattern = [2.0, 2.0].into_iter().collect();
    let mut scene = Scene::default();
    scene.stroke(
        &style,
        Affine::IDENTITY,
        Color::from_rgba8(0, 0, 0, 255),
        None,
        &kurbo::Line::new((0.0, 6.0), (12.0, 6.0)),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 12, 12);
    let dark = (0..12).filter(|x| pixel(&pixmap, *x, 6).0 < 100).count();
    let light = (0..12).filter(|x| pixel(&pixmap, *x, 6).0 > 200).count();
    assert!(dark > 0, "dash should paint some pixels");
    assert!(light > 0, "dash should leave gaps");
}

#[test]
fn filter_brightness_changes_pixels() {
    let filter = Filter::single(
        FilterEffect::brightness(2.0),
        kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    let mut scene = Scene::default();
    scene.push_layer(
        AnyFill::NonZero,
        peniko::Mix::Normal,
        1.0,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        Some(Arc::new(filter)),
        None,
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(128, 128, 128, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    assert!(
        pixel(&pixmap, 5, 5).0 > 160,
        "brightness filter should lighten the gray: {:?}",
        pixel(&pixmap, 5, 5)
    );
}

#[test]
fn gradient_stroke_is_painted() {
    let gradient = Gradient::new_linear((0.0, 0.0), (12.0, 0.0)).with_stops([
        (0.0, Color::from_rgba8(0, 0, 0, 255)),
        (1.0, Color::from_rgba8(255, 255, 255, 255)),
    ]);
    let mut scene = Scene::default();
    scene.stroke(
        &kurbo::Stroke::new(3.0),
        Affine::IDENTITY,
        Paint::Gradient(&gradient),
        None,
        &kurbo::Line::new((0.0, 5.0), (12.0, 5.0)),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 12, 12);
    let left = pixel(&pixmap, 1, 5).0;
    let right = pixel(&pixmap, 10, 5).0;
    assert!(left < 120, "left of gradient stroke should be dark: {left}");
    assert!(
        right > 120,
        "right of gradient stroke should be light: {right}"
    );
}

fn half_red_blue_image() -> peniko::ImageData {
    // 4x2 image: left half red, right half blue, in straight RGBA.
    let mut data = Vec::new();
    for _y in 0..2 {
        for x in 0..4 {
            if x < 2 {
                data.extend_from_slice(&[255, 0, 0, 255]);
            } else {
                data.extend_from_slice(&[0, 0, 255, 255]);
            }
        }
    }
    peniko::ImageData {
        data: data.into(),
        format: ImageFormat::Rgba8,
        alpha_type: peniko::ImageAlphaType::Alpha,
        width: 4,
        height: 2,
    }
}

fn checker_pattern() -> anyrender::Pattern {
    let mut tile_scene = Scene::default();
    tile_scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 1.0, 1.0),
        AntiAliasing::Enabled,
    );
    anyrender::Pattern::new(tile_scene, kurbo::Rect::new(0.0, 0.0, 2.0, 2.0))
}

#[test]
fn pattern_fill_repeats_the_tile_with_transparency() {
    let mut scene = Scene::default();
    let paint = Paint::Pattern(checker_pattern());
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        &paint,
        None,
        &kurbo::Rect::new(0.0, 0.0, 6.0, 4.0),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 6, 4);
    assert_eq!(pixel(&pixmap, 0, 0), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 1, 0), (255, 255, 255, 255));
    assert_eq!(pixel(&pixmap, 2, 0), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 0, 1), (255, 255, 255, 255));
    assert_eq!(pixel(&pixmap, 2, 2), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 3, 3), (255, 255, 255, 255));
}

#[test]
fn pattern_fill_follows_the_shape_transform() {
    let mut scene = Scene::default();
    let paint = Paint::Pattern(checker_pattern());
    scene.fill(
        AnyFill::NonZero,
        Affine::scale(2.0),
        &paint,
        None,
        &kurbo::Rect::new(0.0, 0.0, 4.0, 4.0),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 8, 8);
    assert_eq!(pixel(&pixmap, 0, 0), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 1, 1), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 2, 0), (255, 255, 255, 255));
    assert_eq!(pixel(&pixmap, 4, 4), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 6, 6), (255, 255, 255, 255));
}

#[test]
fn pattern_fill_follows_the_brush_transform() {
    let mut scene = Scene::default();
    let paint = Paint::Pattern(checker_pattern());
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        &paint,
        Some(Affine::scale(2.0)),
        &kurbo::Rect::new(0.0, 0.0, 8.0, 8.0),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 8, 8);
    assert_eq!(pixel(&pixmap, 0, 0), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 2, 0), (255, 255, 255, 255));
    assert_eq!(pixel(&pixmap, 4, 4), (255, 0, 0, 255));
}

#[test]
fn pattern_stroke_paints_the_tile() {
    let mut scene = Scene::default();
    let paint = Paint::Pattern(checker_pattern());
    scene.stroke(
        &kurbo::Stroke::new(4.0),
        Affine::IDENTITY,
        &paint,
        None,
        &kurbo::Line::new((0.0, 2.0), (8.0, 2.0)),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 8, 4);
    let red = (0..8)
        .flat_map(|x| (0..4).map(move |y| (x, y)))
        .filter(|(x, y)| {
            let (r, g, _b, a) = pixel(&pixmap, *x as u32, *y as u32);
            a == 255 && r > 200 && g < 40
        })
        .count();
    let white = (0..8)
        .flat_map(|x| (0..4).map(move |y| (x, y)))
        .filter(|(x, y)| {
            let (r, g, b, a) = pixel(&pixmap, *x as u32, *y as u32);
            a == 255 && r > 200 && g > 200 && b > 200
        })
        .count();
    assert!(
        red > 4 && white > 4,
        "pattern stroke should alternate red and white, got red={red} white={white}"
    );
}

#[test]
fn sweep_gradient_fill_is_painted() {
    let gradient = Gradient::new_sweep((8.0, 8.0), 0.0, std::f32::consts::TAU).with_stops([
        (0.0, Color::from_rgba8(0, 0, 0, 255)),
        (0.5, Color::from_rgba8(255, 255, 255, 255)),
        (1.0, Color::from_rgba8(0, 0, 0, 255)),
    ]);
    let mut scene = Scene::default();
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Paint::Gradient(&gradient),
        None,
        &kurbo::Rect::new(0.0, 0.0, 16.0, 16.0),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 16, 16);
    let right = pixel(&pixmap, 14, 8).0;
    let left = pixel(&pixmap, 1, 8).0;
    assert!(right < 80, "sweep start should be dark: {right}");
    assert!(left > 200, "sweep midpoint should be light: {left}");
}

#[test]
fn image_fill_samples_pixels() {
    let image = half_red_blue_image();
    let brush = peniko::ImageBrush {
        image: &image,
        sampler: peniko::ImageSampler::default(),
    };
    let mut scene = Scene::default();
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Paint::Image(brush),
        None,
        &kurbo::Rect::new(0.0, 0.0, 4.0, 2.0),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 4, 2);
    assert_eq!(pixel(&pixmap, 0, 0), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 3, 0), (0, 0, 255, 255));
}

#[test]
fn image_fill_repeats_with_sampler_extend() {
    let image = half_red_blue_image();
    let sampler = peniko::ImageSampler {
        x_extend: PenikoExtend::Repeat,
        ..Default::default()
    };
    let brush = peniko::ImageBrush {
        image: &image,
        sampler,
    };
    let mut scene = Scene::default();
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Paint::Image(brush),
        None,
        &kurbo::Rect::new(0.0, 0.0, 8.0, 2.0),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 8, 2);
    assert_eq!(pixel(&pixmap, 0, 0), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 3, 0), (0, 0, 255, 255));
    assert_eq!(pixel(&pixmap, 4, 0), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 7, 0), (0, 0, 255, 255));
}

#[test]
fn image_fill_respects_shape_mask_and_clip() {
    let image = half_red_blue_image();
    let brush = peniko::ImageBrush {
        image: &image,
        sampler: peniko::ImageSampler::default(),
    };
    let mut scene = Scene::default();
    scene.push_clip_layer(
        AnyFill::NonZero,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 2.0, 2.0),
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Paint::Image(brush),
        None,
        &kurbo::Rect::new(0.0, 0.0, 4.0, 2.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 4, 2);
    assert_eq!(pixel(&pixmap, 0, 0), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 3, 0), (255, 255, 255, 255));
}

#[test]
fn multiply_layer_blend_darkens() {
    let mut scene = Scene::default();
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.push_layer(
        AnyFill::NonZero,
        peniko::Mix::Multiply,
        1.0,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        None,
        None,
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(0, 0, 255, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    assert_eq!(pixel(&pixmap, 5, 5), (0, 0, 0, 255));
}

#[test]
fn disabled_antialiasing_snaps_fill_edges() {
    let mut scene = Scene::default();
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(0, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.25, 0.25, 8.75, 8.75),
        AntiAliasing::Disabled,
    );
    let pixmap = render_tiny(&scene, 10, 10);
    for y in 0..10 {
        for x in 0..10 {
            let value = pixel(&pixmap, x, y).0;
            assert!(
                value == 0 || value == 255,
                "non-antialiased fill left an intermediate pixel at ({x},{y}): {value}"
            );
        }
    }

    let mut smooth = Scene::default();
    smooth.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(0, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.25, 0.25, 8.75, 8.75),
        AntiAliasing::Enabled,
    );
    let smooth = render_tiny(&smooth, 10, 10);
    assert!(
        (0..10).any(|x| {
            let value = pixel(&smooth, x, 0).0;
            value > 0 && value < 255
        }),
        "the enabled path should still antialias its edge"
    );
}

#[test]
fn disabled_antialiasing_snaps_stroke_edges() {
    let mut scene = Scene::default();
    scene.stroke(
        &kurbo::Stroke::new(3.0),
        Affine::IDENTITY,
        Color::from_rgba8(0, 0, 0, 255),
        None,
        &kurbo::Line::new((0.0, 0.5), (10.0, 9.5)),
        AntiAliasing::Disabled,
    );
    let pixmap = render_tiny(&scene, 10, 10);
    for y in 0..10 {
        for x in 0..10 {
            let value = pixel(&pixmap, x, y).0;
            assert!(
                value == 0 || value == 255,
                "non-antialiased stroke left an intermediate pixel at ({x},{y}): {value}"
            );
        }
    }
}

#[test]
fn mask_layer_clips_without_painting_its_content() {
    let mut scene = Scene::default();
    scene.push_layer(
        AnyFill::NonZero,
        peniko::Mix::Normal,
        1.0,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        None,
        None,
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.push_mask_layer(
        AnyFill::NonZero,
        anyrender::MaskMode::Alpha,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 5.0, 10.0),
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(0, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    assert_eq!(
        pixel(&pixmap, 2, 5),
        (255, 0, 0, 255),
        "inside the mask the layer content must stay red, not be painted black"
    );
    assert_eq!(
        pixel(&pixmap, 7, 5),
        (255, 255, 255, 255),
        "the parent layer is cleared outside the mask's clip shape"
    );
}

#[test]
fn mask_layer_alpha_scales_the_parent() {
    let mut scene = Scene::default();
    scene.push_layer(
        AnyFill::NonZero,
        peniko::Mix::Normal,
        1.0,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        None,
        None,
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.push_mask_layer(
        AnyFill::NonZero,
        anyrender::MaskMode::Alpha,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(0, 0, 0, 128),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    let (r, g, b, a) = pixel(&pixmap, 5, 5);
    assert_eq!(a, 255);
    assert_eq!(r, 255);
    assert!(
        (100..=155).contains(&g) && g == b,
        "half-alpha mask should leave the red layer half transparent: {:?}",
        (r, g, b, a)
    );
}

#[test]
fn luminance_mask_uses_luminance_times_alpha() {
    let mut scene = Scene::default();
    scene.push_layer(
        AnyFill::NonZero,
        peniko::Mix::Normal,
        1.0,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        None,
        None,
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.push_mask_layer(
        AnyFill::NonZero,
        anyrender::MaskMode::Luminance,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(0, 255, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    let (r, g, b, a) = pixel(&pixmap, 5, 5);
    assert_eq!(a, 255);
    assert_eq!(r, 255);
    assert!(
        (55..=95).contains(&g) && g == b,
        "green has ~0.715 luminance, so the red layer should be ~71% opaque: {:?}",
        (r, g, b, a)
    );
}

#[test]
fn nested_clip_layers_restore_outer_clip() {
    let mut scene = Scene::default();
    scene.push_clip_layer(
        AnyFill::NonZero,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 4.0, 4.0),
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.push_clip_layer(
        AnyFill::NonZero,
        Affine::IDENTITY,
        &kurbo::Rect::new(2.0, 2.0, 6.0, 6.0),
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(0, 255, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(0, 0, 255, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    assert_eq!(pixel(&pixmap, 1, 1), (0, 0, 255, 255));
    assert_eq!(pixel(&pixmap, 3, 3), (0, 0, 255, 255));
    assert_eq!(pixel(&pixmap, 5, 5), (255, 255, 255, 255));
}

#[test]
fn triangle_clip_is_not_treated_as_full_page() {
    let mut triangle = kurbo::BezPath::new();
    triangle.move_to((0.0, 0.0));
    triangle.line_to((0.0, 10.0));
    triangle.line_to((10.0, 10.0));
    triangle.close_path();
    let mut scene = Scene::default();
    scene.push_clip_layer(AnyFill::NonZero, Affine::IDENTITY, &triangle);
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    assert_eq!(pixel(&pixmap, 1, 8), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 9, 0), (255, 255, 255, 255));
}

#[test]
fn full_page_clip_layer_is_a_noop() {
    let mut scene = Scene::default();
    scene.push_clip_layer(
        AnyFill::NonZero,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(0, 128, 0, 255),
        None,
        &kurbo::Rect::new(2.0, 2.0, 8.0, 8.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    assert_eq!(pixel(&pixmap, 5, 5), (0, 128, 0, 255));
    assert_eq!(pixel(&pixmap, 0, 0), (255, 255, 255, 255));
}

#[test]
fn downscale_premultiplied_matches_the_sequential_filter() {
    // Large enough that the parallel path (several destination bands) is
    // taken; its output must be byte-identical to one thread doing all of
    // it.
    let (sw, sh, dw, dh) = (701usize, 617usize, 323usize, 281usize);
    let mut src = vec![0u8; sw * sh * 4];
    for (index, byte) in src.iter_mut().enumerate() {
        *byte = (index * 37 % 251) as u8;
    }
    let mut col_ranges = Vec::with_capacity(dw);
    for dx in 0..dw {
        col_ranges.push(super_images::box_range(dx, sw, dw));
    }
    let mut row_map = vec![0u32; sh];
    let mut counts = vec![0u32; dw * dh];
    for dy in 0..dh {
        let (sy0, sy1) = super_images::box_range(dy, sh, dh);
        for slot in &mut row_map[sy0..sy1] {
            *slot = dy as u32;
        }
        for (dx, &(sx0, sx1)) in col_ranges.iter().enumerate() {
            counts[dy * dw + dx] = ((sy1 - sy0) * (sx1 - sx0)) as u32;
        }
    }
    let source = src.as_chunks::<4>().0;
    let mut expected = vec![0u8; dw * dh * 4];
    super_images::accumulate_downscaled_rows(
        source,
        &col_ranges,
        &counts,
        &row_map,
        dw,
        sw,
        0,
        sh,
        0,
        &mut expected,
    );
    let actual =
        super_images::downscale_premultiplied(&src, sw as u32, sh as u32, dw as u32, dh as u32);
    assert_eq!(actual, expected);
}

#[test]
fn downscale_premultiplied_averages_source_blocks() {
    // 4x4 image with solid 2x2 quadrants, downscaled to 2x2.
    let quadrants = [
        [255u8, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 255],
    ];
    let mut src = Vec::new();
    for y in 0..4 {
        for x in 0..4 {
            let q = (y / 2) * 2 + (x / 2);
            src.extend_from_slice(&quadrants[q]);
        }
    }
    let out = downscale_premultiplied(&src, 4, 4, 2, 2);
    assert_eq!(&out[0..4], &quadrants[0]);
    assert_eq!(&out[4..8], &quadrants[1]);
    assert_eq!(&out[8..12], &quadrants[2]);
    assert_eq!(&out[12..16], &quadrants[3]);
}

#[test]
fn minified_image_fill_matches_box_filter() {
    let quadrants = [
        [255u8, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 255],
    ];
    let mut data = Vec::new();
    for y in 0..4 {
        for x in 0..4 {
            data.extend_from_slice(&quadrants[(y / 2) * 2 + (x / 2)]);
        }
    }
    let image = peniko::ImageData {
        data: data.into(),
        format: ImageFormat::Rgba8,
        alpha_type: peniko::ImageAlphaType::Alpha,
        width: 4,
        height: 4,
    };
    let brush = peniko::ImageBrush {
        image: &image,
        sampler: peniko::ImageSampler::default(),
    };
    let mut scene = Scene::default();
    // Shape covers the image; the fill transform halves it into 2x2 device
    // pixels, so the pre-scaled path must average each 2x2 quadrant.
    scene.fill(
        AnyFill::NonZero,
        Affine::scale(0.5),
        Paint::Image(brush),
        None,
        &kurbo::Rect::new(0.0, 0.0, 4.0, 4.0),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 2, 2);
    assert_eq!(pixel(&pixmap, 0, 0), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 1, 0), (0, 255, 0, 255));
    assert_eq!(pixel(&pixmap, 0, 1), (0, 0, 255, 255));
    assert_eq!(pixel(&pixmap, 1, 1), (255, 255, 255, 255));
}

#[test]
fn fixed_point_bilinear_matches_float_sampler() {
    let mut data = Vec::new();
    for y in 0..3u32 {
        for x in 0..5u32 {
            data.extend_from_slice(&[
                (x * 47 + y * 13) as u8,
                (x * 19 + y * 71) as u8,
                (x * 89 + y * 29) as u8,
                255,
            ]);
        }
    }
    let sampler = peniko::ImageSampler::default();
    for extend in [
        PenikoExtend::Pad,
        PenikoExtend::Repeat,
        PenikoExtend::Reflect,
    ] {
        let sampler = peniko::ImageSampler {
            x_extend: extend,
            y_extend: extend,
            ..sampler
        };
        for (x, y) in [
            (0.3f32, 0.4f32),
            (1.7, 2.2),
            (2.5, 1.5),
            (4.2, 2.8),
            (-0.6, 1.4),
            (5.3, -0.2),
        ] {
            let float = sample_image(&data, 5, 3, x, y, &sampler);
            let fixed = sample_image_fixed(
                &data,
                5,
                3,
                (((x - 0.5) * 65536.0).round()) as i64,
                (((y - 0.5) * 65536.0).round()) as i64,
                &sampler,
            );
            let float = [float.0, float.1, float.2, float.3];
            let fixed = [fixed.0, fixed.1, fixed.2, fixed.3];
            for channel in 0..4 {
                let diff = (i16::from(float[channel]) - i16::from(fixed[channel])).abs();
                assert!(
                    diff <= 2,
                    "channel {channel} differs by {diff} at ({x},{y}) {extend:?}: float={float:?} fixed={fixed:?}"
                );
            }
        }
    }
}

#[test]
fn bgra_premultiplied_image_is_unpremultiplied() {
    // Straight (0, 0, 255, 128) stored as premultiplied BGRA.
    let data = vec![128u8, 0, 0, 128];
    let image = peniko::ImageData {
        data: data.into(),
        format: ImageFormat::Bgra8,
        alpha_type: peniko::ImageAlphaType::AlphaPremultiplied,
        width: 1,
        height: 1,
    };
    let brush = peniko::ImageBrush {
        image: &image,
        sampler: peniko::ImageSampler {
            quality: peniko::ImageQuality::Low,
            ..Default::default()
        },
    };
    let mut scene = Scene::default();
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Paint::Image(brush),
        None,
        &kurbo::Rect::new(0.0, 0.0, 1.0, 1.0),
        AntiAliasing::Enabled,
    );
    let pixmap = render_tiny(&scene, 1, 1);
    let (r, g, b, a) = pixel(&pixmap, 0, 0);
    assert!(b > 240, "blue should stay saturated, got {b}");
    assert!(
        (100..=160).contains(&r),
        "red should be half blended, got {r}"
    );
    assert_eq!(g, r);
    assert_eq!(a, 255);
}

#[test]
fn drop_shadow_filter_offsets_the_shadow() {
    let filter = Filter::single(
        FilterEffect::drop_shadow(2.0, 2.0, 0.0, Color::from_rgba8(0, 0, 0, 255)),
        kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    let mut scene = Scene::default();
    scene.push_layer(
        AnyFill::NonZero,
        peniko::Mix::Normal,
        1.0,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        Some(Arc::new(filter)),
        None,
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(1.0, 1.0, 3.0, 3.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    assert_eq!(pixel(&pixmap, 2, 2), (255, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 4, 4), (0, 0, 0, 255));
    assert_eq!(pixel(&pixmap, 7, 7), (255, 255, 255, 255));
}

/// A blurred layer is filtered and composited only where it can reach: the
/// blur must still spread around the shape it holds.
#[test]
fn a_blurred_layer_spreads_around_its_shape() {
    let filter = Filter::single(
        FilterEffect::blur(2.0),
        kurbo::Rect::new(20.0, 20.0, 80.0, 80.0),
    );
    let mut scene = Scene::default();
    scene.push_layer(
        AnyFill::NonZero,
        peniko::Mix::Normal,
        1.0,
        Affine::IDENTITY,
        &kurbo::Rect::new(20.0, 20.0, 80.0, 80.0),
        Some(Arc::new(filter)),
        None,
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(30.0, 30.0, 50.0, 50.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 100, 100);
    // Above the red box, inside the layer's region: the blur reaches here.
    let above = pixel(&pixmap, 40, 24).0;
    assert!(
        above > 0,
        "the blur did not spread above the shape: {above}"
    );
    // Outside the layer's region the page is untouched.
    assert_eq!(pixel(&pixmap, 5, 5), (255, 255, 255, 255));
    assert_eq!(pixel(&pixmap, 95, 95), (255, 255, 255, 255));
}

/// A filtered layer entirely below the page draws nothing (the chunk scene
/// holds every line; only the page window is painted).
#[test]
fn a_layer_below_the_page_draws_nothing() {
    let filter = Filter::single(
        FilterEffect::blur(2.0),
        kurbo::Rect::new(10.0, 150.0, 90.0, 190.0),
    );
    let mut scene = Scene::default();
    scene.push_layer(
        AnyFill::NonZero,
        peniko::Mix::Normal,
        1.0,
        Affine::IDENTITY,
        &kurbo::Rect::new(10.0, 150.0, 90.0, 190.0),
        Some(Arc::new(filter)),
        None,
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 0, 0, 255),
        None,
        &kurbo::Rect::new(20.0, 160.0, 80.0, 180.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 100, 100);
    assert!(
        pixmap
            .pixels()
            .iter()
            .all(|pixel| pixel.red() == 255 && pixel.green() == 255 && pixel.blue() == 255),
        "an off-page filtered layer painted something"
    );
}

#[test]
fn gaussian_blur_filter_spreads_a_rect() {
    let filter = Filter::single(
        FilterEffect::blur(1.5),
        kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    let mut scene = Scene::default();
    scene.push_layer(
        AnyFill::NonZero,
        peniko::Mix::Normal,
        1.0,
        Affine::IDENTITY,
        &kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        Some(Arc::new(filter)),
        None,
    );
    scene.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(0, 0, 0, 255),
        None,
        &kurbo::Rect::new(3.0, 3.0, 7.0, 7.0),
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    let pixmap = render_tiny(&scene, 10, 10);
    let center = pixel(&pixmap, 5, 5).0;
    let near = pixel(&pixmap, 1, 5).0;
    let far = pixel(&pixmap, 9, 9).0;
    assert!(
        center < 120,
        "blurred rect center should stay dark: {center}"
    );
    assert!(
        near > center,
        "blur should fade from the rect: near={near} center={center}"
    );
    assert!(far > 240, "far pixels should stay white: {far}");
}

#[test]
fn rgba_to_gray_composites_premultiplied_pixels_over_white() {
    // Half-transparent white premultiplied is (128, 128, 128, 128): over
    // white it is white, not the 191 a double alpha multiply produced.
    assert_eq!(rgba_to_gray(&[128, 128, 128, 128], 1)[0], 255);
    // Half-transparent black premultiplied is (0, 0, 0, 128): over white
    // that is the uncovered 127.
    assert_eq!(rgba_to_gray(&[0, 0, 0, 128], 1)[0], 127);
    // Opaque pixels still take the plain luma path.
    assert_eq!(rgba_to_gray(&[255, 0, 0, 255], 1)[0], 76);
}

#[test]
fn blending_into_a_transparent_destination_stays_premultiplied() {
    let mut data = [0u8, 0, 0, 0];
    blend_pixel_data(&mut data, 1, 0, 0, 255, 0, 0, 0.5);
    // Premultiplied 50% red: half the colour and half the alpha. Storing
    // straight red (255) here would make the layer composite brighter
    // than its own alpha allows.
    assert_eq!(data, [127, 0, 0, 127]);
}

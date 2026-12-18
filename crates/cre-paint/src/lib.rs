use std::path::Path;
use std::sync::Arc;

#[cfg(test)]
use anyrender::AntiAliasing;
use anyrender::recording::RenderCommand;
use anyrender::{Paint, Scene};
use kurbo::{Affine, BezPath, PathEl, Point, Shape, Stroke};
use peniko::{Color, Fill as AnyFill, Gradient, GradientKind};
use tiny_skia::{
    FillRule, GradientStop as SkGradientStop, LineCap, LineJoin,
    LinearGradient as SkLinearGradient, Mask, Paint as SkPaint, PathBuilder, Pixmap, PixmapRef,
    RadialGradient as SkRadialGradient, Shader, SpreadMode, Stroke as SkStroke,
    SweepGradient as SkSweepGradient, Transform,
};

mod glyphs;
mod images;
mod masks;
mod raster;

// Keep the scene rasteriser and the shared helpers behind one narrow facade.
pub(crate) use masks::{crop_mask, full_page_path, intersect_optional, shape_mask};

#[cfg(test)]
use peniko::{Extend as PenikoExtend, ImageFormat};
#[cfg(test)]
use std::collections::HashMap;

pub(crate) use glyphs::glyph_coverage_lut;
#[cfg(test)]
pub(crate) use glyphs::{GlyphBitmap, GlyphRaster};
pub use glyphs::{GlyphHinting, PaintCache};
pub(crate) use glyphs::{GlyphOptions, draw_glyphs, draw_glyphs_with_brush};
pub(crate) use images::{
    ImageCache, draw_fill_shader, draw_image_fill, filter_quality, gradient_shader, kurbo_to_skia,
    premultiplied_rgba, skia_paint, spread_mode,
};
pub use images::{ImageFit, PlacedImage, draw_placed_images};
pub(crate) use masks::{shape_mask_with_aa, to_skia_path};

#[derive(Clone)]
pub struct PageBitmap {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl PageBitmap {
    pub fn new(width: u32, height: u32, background: u8) -> Self {
        Self {
            width,
            height,
            data: vec![background; (width * height) as usize],
        }
    }

    pub fn write_pgm(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        let mut out = format!("P5\n{} {}\n255\n", self.width, self.height).into_bytes();
        out.extend_from_slice(&self.data);
        std::fs::write(path, out)
    }
}
/// `CRE_RENDER_PROFILE` asked for per-page timings (read once).
fn render_profile_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("CRE_RENDER_PROFILE").is_some())
}

#[allow(clippy::too_many_arguments)]
pub fn render_page(
    scene: &Scene,
    width: u32,
    height: u32,
    page_top: f32,
    clip_left: f32,
    clip_right: f32,
    clip_top: f32,
    clip_bottom: f32,
    background: u32,
    font_gamma: f32,
    hinting: GlyphHinting,
    images: &[PlacedImage],
) -> (Arc<PageBitmap>, usize, usize) {
    let mut cache = PaintCache::new();
    render_page_cached(
        scene,
        width,
        height,
        page_top,
        clip_left,
        clip_right,
        clip_top,
        clip_bottom,
        background,
        font_gamma,
        hinting,
        images,
        &mut cache,
    )
}

/// `render_page` with a caller-owned glyph cache, so page turns reuse the
/// masks painted for the previous page.
#[allow(clippy::too_many_arguments)]
pub fn render_page_cached(
    scene: &Scene,
    width: u32,
    height: u32,
    page_top: f32,
    clip_left: f32,
    clip_right: f32,
    clip_top: f32,
    clip_bottom: f32,
    background: u32,
    font_gamma: f32,
    hinting: GlyphHinting,
    images: &[PlacedImage],
    cache: &mut PaintCache,
) -> (Arc<PageBitmap>, usize, usize) {
    #[cfg(feature = "vello-cpu")]
    if images.is_empty() && vello_backend_requested() {
        return render_page_vello(
            scene,
            width,
            height,
            page_top,
            clip_left,
            clip_right,
            clip_top,
            clip_bottom,
            background,
        );
    }
    let profile = render_profile_enabled();
    let started = std::time::Instant::now();
    let page_transform = Affine::translate((0.0, -page_top as f64));
    let local_top = (clip_top - page_top).clamp(0.0, height as f32);
    let local_bottom = (clip_bottom - page_top).clamp(0.0, height as f32);
    let clip_mask = page_clip_mask(
        width,
        height,
        clip_left,
        clip_right,
        local_top,
        local_bottom,
    );
    let (rasterizer, image_count, image_surface) = raster::Rasterizer::new(
        scene,
        width,
        height,
        page_transform,
        local_top,
        local_bottom,
        font_gamma,
        hinting,
        background,
        clip_mask.clone(),
        cache,
    );
    let raster_started = std::time::Instant::now();
    let mut pixmap = rasterizer.run(scene);
    draw_placed_images(&mut pixmap, images, clip_mask.as_ref());
    let raster_ms = raster_started.elapsed().as_secs_f64() * 1000.0;

    let convert_started = std::time::Instant::now();
    let data = cache.finish_gray_scratch(pixmap, width, height);
    if profile {
        eprintln!(
            "  paint parts: setup={:.2}ms raster={raster_ms:.2}ms convert={:.2}ms glyphs={} bytes={}",
            (raster_started - started).as_secs_f64() * 1000.0,
            convert_started.elapsed().as_secs_f64() * 1000.0,
            cache.glyph_entries(),
            cache.cached_bytes()
        );
    }

    (
        Arc::new(PageBitmap {
            width,
            height,
            data,
        }),
        image_count,
        image_surface,
    )
}

#[allow(clippy::type_complexity)]
pub fn image_draw_stats_and_rects_identity(
    scene: &Scene,
    width: u32,
    height: u32,
    local_top: f32,
    local_bottom: f32,
) -> (usize, usize, Vec<(f32, f32, f32, f32)>) {
    image_draw_stats_and_rects(
        scene,
        width,
        height,
        Affine::scale(1.0),
        local_top,
        local_bottom,
    )
}

#[allow(clippy::type_complexity)]
pub fn image_draw_stats_and_rects(
    scene: &Scene,
    width: u32,
    height: u32,
    page_transform: Affine,
    local_top: f32,
    local_bottom: f32,
) -> (usize, usize, Vec<(f32, f32, f32, f32)>) {
    let viewport_width = width as f32;
    let viewport_top = local_top.max(0.0);
    let viewport_bottom = local_bottom.min(height as f32);
    let mut count = 0usize;
    let mut surface = 0usize;
    let mut rects: Vec<(f32, f32, f32, f32)> = Vec::new();
    for command in &scene.commands {
        if let RenderCommand::Fill(cmd) = command
            && matches!(cmd.brush, Paint::Image(_))
            && let Some((left, top, right, bottom)) =
                path_bounds(&cmd.shape, page_transform * cmd.transform)
        {
            let visible_left = left.clamp(0.0, viewport_width);
            let visible_right = right.clamp(0.0, viewport_width);
            let visible_top = top.clamp(viewport_top, viewport_bottom);
            let visible_bottom = bottom.clamp(viewport_top, viewport_bottom);
            if visible_right <= visible_left || visible_bottom <= visible_top {
                continue;
            }
            count += 1;
            let area =
                (visible_right - visible_left) as f64 * (visible_bottom - visible_top) as f64;
            surface += area.clamp(0.0, f64::MAX).ceil() as usize;
            rects.push((
                visible_left.floor(),
                visible_top.floor(),
                visible_right.ceil(),
                visible_bottom.ceil(),
            ));
        }
    }
    (count, surface, rects)
}

fn image_draw_stats(
    scene: &Scene,
    width: u32,
    height: u32,
    page_transform: Affine,
    local_top: f32,
    local_bottom: f32,
) -> (usize, usize) {
    let viewport_width = width as f32;
    let viewport_top = local_top.max(0.0);
    let viewport_bottom = local_bottom.min(height as f32);
    let mut count = 0usize;
    let mut surface = 0usize;
    for command in &scene.commands {
        if let RenderCommand::Fill(cmd) = command
            && matches!(cmd.brush, Paint::Image(_))
            && let Some((left, top, right, bottom)) =
                path_bounds(&cmd.shape, page_transform * cmd.transform)
        {
            let visible_left = left.clamp(0.0, viewport_width);
            let visible_right = right.clamp(0.0, viewport_width);
            let visible_top = top.clamp(viewport_top, viewport_bottom);
            let visible_bottom = bottom.clamp(viewport_top, viewport_bottom);
            if visible_right <= visible_left || visible_bottom <= visible_top {
                continue;
            }
            count += 1;
            let area =
                (visible_right - visible_left) as f64 * (visible_bottom - visible_top) as f64;
            surface += area.clamp(0.0, f64::MAX).ceil() as usize;
        }
    }
    (count, surface)
}

fn path_bounds(shape: &BezPath, transform: Affine) -> Option<(f32, f32, f32, f32)> {
    let max_float = f32::MAX;
    let mut min_x = max_float;
    let mut min_y = max_float;
    let mut max_x = -max_float;
    let mut max_y = -max_float;
    let mut found = false;
    let mut add_point = |p: Point| {
        let p = transform * p;
        let px = p.x as f32;
        let py = p.y as f32;
        if px.is_nan() || py.is_nan() {
            return;
        }
        found = true;
        min_x = min_x.min(px);
        max_x = max_x.max(px);
        min_y = min_y.min(py);
        max_y = max_y.max(py);
    };
    for element in shape.iter() {
        match element {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => add_point(p),
            PathEl::QuadTo(p1, p2) => {
                add_point(p1);
                add_point(p2);
            }
            PathEl::CurveTo(p1, p2, p3) => {
                add_point(p1);
                add_point(p2);
                add_point(p3);
            }
            PathEl::ClosePath => {}
        }
    }
    if found {
        Some((min_x, min_y, max_x, max_y))
    } else {
        None
    }
}

fn solid_color(paint: &Paint) -> Option<Color> {
    match paint {
        Paint::Solid(color) => Some(*color),
        _ => None,
    }
}

fn page_clip_mask(
    width: u32,
    height: u32,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
) -> Option<Mask> {
    // Clip slightly inward so a fractional page edge cannot expose the layer
    // behind it (for example the red solid under a white pattern).
    let left = left.ceil().max(0.0);
    let right = right.floor().min(width as f32);
    let top = top.ceil().max(0.0);
    let bottom = bottom.floor().min(height as f32);
    if left <= 0.0 && right >= width as f32 && top <= 0.0 && bottom >= height as f32 {
        return None;
    }
    let mut mask = Mask::new(width, height)?;
    let mut builder = PathBuilder::new();
    // An empty rectangle leaves the mask zeroed, which clips everything.
    if let Some(rect) = tiny_skia::Rect::from_ltrb(left, top, right, bottom) {
        builder.push_rect(rect);
        let path = builder.finish()?;
        // A hard edge is important: with anti-aliasing, two stacked layers
        // (a red background and a white pattern) each blend with the page
        // background at the clip boundary, leaving a coloured fringe.
        mask.fill_path(&path, FillRule::Winding, false, Transform::identity());
    }
    Some(mask)
}

/// Converts premultiplied RGBA pixels to the 8-bit gray page bitmap.
///
/// The formula matches the per-pixel version this replaces (Rec. 601 luma,
/// composited over white), but reads the pixmap as `u32` words and writes into
/// a preallocated buffer, which is a third of the cost on a full page.
pub(crate) fn rgba_to_gray(rgba: &[u8], pixels: usize) -> Vec<u8> {
    let mut out = vec![0u8; pixels];
    let words = rgba.as_chunks::<4>().0;
    for (slot, pixel) in out.iter_mut().zip(words.iter().take(pixels)) {
        let r = u32::from(pixel[0]);
        let g = u32::from(pixel[1]);
        let b = u32::from(pixel[2]);
        let luma = (r * 299 + g * 587 + b * 114) / 1000;
        let a = u32::from(pixel[3]);
        // Most page pixels are opaque (the background and solid glyph cores);
        // only anti-aliased edges need the composite over white. `luma`
        // already carries the alpha (the pixmap is premultiplied), so the
        // composite only adds the uncovered fraction, 255 - a; multiplying by
        // `a` again would darken every anti-aliased edge.
        *slot = if a == 255 {
            luma as u8
        } else {
            (luma + 255 - a).min(255) as u8
        };
    }
    out
}

fn draw_fill(
    pixmap: &mut Pixmap,
    shape: &BezPath,
    transform: Affine,
    color: Color,
    fill: AnyFill,
    clip_mask: Option<&Mask>,
    anti_alias: bool,
) {
    let mut paint = skia_paint(color);
    paint.anti_alias = anti_alias;
    // A page is mostly backgrounds and boxes: axis-aligned, pixel-aligned
    // rectangles. `fill_rect` blends rows directly instead of running the
    // coverage rasterizer, and for integral edges the result is identical.
    if fill == AnyFill::NonZero
        && let Some(rect) = axis_aligned_rect(shape, transform)
    {
        pixmap.fill_rect(rect, &paint, Transform::identity(), clip_mask);
        return;
    }
    let path = to_skia_path(shape, transform);
    let Some(path) = path else { return };
    let rule = match fill {
        AnyFill::NonZero => FillRule::Winding,
        AnyFill::EvenOdd => FillRule::EvenOdd,
    };
    pixmap.fill_path(&path, &paint, rule, Transform::identity(), clip_mask);
}

/// True when the shape's transformed bounds cover the whole page bitmap.
pub(crate) fn covers_page(shape: &BezPath, transform: Affine, width: u32, height: u32) -> bool {
    let bounds = shape.bounding_box();
    let top_left = transform * kurbo::Point::new(bounds.x0, bounds.y0);
    let bottom_right = transform * kurbo::Point::new(bounds.x1, bounds.y1);
    top_left.x <= 0.0
        && top_left.y <= 0.0
        && bottom_right.x >= f64::from(width)
        && bottom_right.y >= f64::from(height)
}

/// The transformed rectangle of a four-corner axis-aligned path whose edges
/// land on whole pixels, or `None` when the shape needs the coverage
/// rasterizer (rotated, curved, sub-pixel edges).
fn axis_aligned_rect(shape: &BezPath, transform: Affine) -> Option<tiny_skia::Rect> {
    let mut points = [(0.0f64, 0.0f64); 4];
    let mut count = 0usize;
    for element in shape.elements() {
        match *element {
            kurbo::PathEl::MoveTo(point) | kurbo::PathEl::LineTo(point) => {
                if count == 4 {
                    return None;
                }
                points[count] = (point.x, point.y);
                count += 1;
            }
            kurbo::PathEl::ClosePath => {}
            _ => return None,
        }
    }
    if count != 4 {
        return None;
    }
    let mut xs = [0.0f64; 4];
    let mut ys = [0.0f64; 4];
    for (index, (x, y)) in points.iter().enumerate() {
        let point = transform * kurbo::Point::new(*x, *y);
        xs[index] = point.x;
        ys[index] = point.y;
    }
    let x0 = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let x1 = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let y0 = ys.iter().copied().fold(f64::INFINITY, f64::min);
    let y1 = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    // Only rectangles: every corner must sit on one of the two edges, and the
    // four corners must be the distinct (x0|x1, y0|y1) pairs.
    for (x, y) in xs.iter().zip(ys.iter()) {
        if (*x - x0).abs() > 0.01 && (*x - x1).abs() > 0.01 {
            return None;
        }
        if (*y - y0).abs() > 0.01 && (*y - y1).abs() > 0.01 {
            return None;
        }
    }
    // Whole-pixel edges keep the raster identical to `fill_path`.
    let aligned = |value: f64| (value - value.round()).abs() < 0.01;
    if !(aligned(x0) && aligned(x1) && aligned(y0) && aligned(y1)) {
        return None;
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    tiny_skia::Rect::from_ltrb(x0 as f32, y0 as f32, x1 as f32, y1 as f32)
}

#[allow(clippy::too_many_arguments)]
fn draw_stroke(
    pixmap: &mut Pixmap,
    shape: &BezPath,
    transform: Affine,
    brush: &Paint,
    brush_transform: Option<Affine>,
    style: &Stroke,
    clip_mask: Option<&Mask>,
    anti_alias: bool,
) {
    // Stroke in the shape's own space, then let tiny-skia transform the
    // outlined stroke (and its dashes) into device space. Transforming the
    // path first while keeping the width in user units paints every stroke at
    // the wrong thickness under SVG/CSS scaling.
    let Some(path) = to_skia_path(shape, Affine::IDENTITY) else {
        return;
    };
    let sk_transform = kurbo_to_skia(transform);
    let dash = if style.dash_pattern.len() >= 2 {
        let array: Vec<f32> = style
            .dash_pattern
            .iter()
            .map(|value| *value as f32)
            .collect();
        tiny_skia::StrokeDash::new(array, style.dash_offset as f32)
    } else {
        None
    };
    let stroke = SkStroke {
        width: style.width as f32,
        line_cap: match style.start_cap {
            kurbo::Cap::Butt => LineCap::Butt,
            kurbo::Cap::Round => LineCap::Round,
            kurbo::Cap::Square => LineCap::Square,
        },
        line_join: match style.join {
            kurbo::Join::Bevel => LineJoin::Bevel,
            kurbo::Join::Miter => LineJoin::Miter,
            kurbo::Join::Round => LineJoin::Round,
        },
        miter_limit: style.miter_limit as f32,
        dash,
    };
    match brush {
        Paint::Solid(color) => {
            let mut paint = skia_paint(*color);
            paint.anti_alias = anti_alias;
            pixmap.stroke_path(&path, &paint, &stroke, sk_transform, clip_mask);
        }
        Paint::Gradient(gradient) => {
            let brush_transform = brush_transform.unwrap_or(Affine::IDENTITY);
            // `stroke_path` applies `sk_transform` to the shader as well, so
            // only the brush transform is set up here.
            if let Some(shader) = gradient_shader(gradient, brush_transform) {
                let paint = SkPaint {
                    shader,
                    anti_alias,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, sk_transform, clip_mask);
            }
        }
        Paint::Image(image) => {
            let brush_transform = brush_transform.unwrap_or(Affine::IDENTITY);
            let sampler = &image.sampler;
            let Some(premultiplied) = premultiplied_rgba(&image.image) else {
                return;
            };
            let Some(image_pixmap) = PixmapRef::from_bytes(
                premultiplied.as_ref(),
                image.image.width,
                image.image.height,
            ) else {
                return;
            };
            let shader = tiny_skia::Pattern::new(
                image_pixmap,
                spread_mode(sampler.x_extend),
                filter_quality(sampler.quality),
                sampler.alpha,
                kurbo_to_skia(brush_transform),
            );
            let paint = SkPaint {
                shader,
                anti_alias,
                ..Default::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, sk_transform, clip_mask);
        }
        _ => {}
    }
}

#[derive(Clone)]
pub struct ColorPageBitmap {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl ColorPageBitmap {
    pub fn new(width: u32, height: u32, background: u32) -> Self {
        let pixel = [
            ((background >> 16) & 0xff) as u8,
            ((background >> 8) & 0xff) as u8,
            (background & 0xff) as u8,
            0xffu8,
        ];
        let data = pixel
            .iter()
            .copied()
            .cycle()
            .take((width * height * 4) as usize)
            .collect();
        Self {
            width,
            height,
            data,
        }
    }
}
#[allow(clippy::too_many_arguments)]
pub fn render_page_rgba(
    scene: &Scene,
    width: u32,
    height: u32,
    page_top: f32,
    clip_left: f32,
    clip_right: f32,
    clip_top: f32,
    clip_bottom: f32,
    background: u32,
    font_gamma: f32,
    hinting: GlyphHinting,
    images: &[PlacedImage],
) -> (Arc<ColorPageBitmap>, usize, usize) {
    #[cfg(feature = "vello-cpu")]
    if images.is_empty() && vello_backend_requested() {
        return render_page_rgba_vello(
            scene,
            width,
            height,
            page_top,
            clip_left,
            clip_right,
            clip_top,
            clip_bottom,
            background,
        );
    }
    let page_transform = Affine::translate((0.0, -page_top as f64));
    let local_top = (clip_top - page_top).clamp(0.0, height as f32);
    let local_bottom = (clip_bottom - page_top).clamp(0.0, height as f32);
    let clip_mask = page_clip_mask(
        width,
        height,
        clip_left,
        clip_right,
        local_top,
        local_bottom,
    );
    let mut cache = PaintCache::new();
    let (rasterizer, image_count, image_surface) = raster::Rasterizer::new(
        scene,
        width,
        height,
        page_transform,
        local_top,
        local_bottom,
        font_gamma,
        hinting,
        background,
        clip_mask.clone(),
        &mut cache,
    );
    let mut pixmap = rasterizer.run(scene);
    draw_placed_images(&mut pixmap, images, clip_mask.as_ref());

    let mut data: Vec<u8> = Vec::with_capacity((width * height * 4) as usize);
    for pixel in pixmap.pixels() {
        data.push(pixel.red());
        data.push(pixel.green());
        data.push(pixel.blue());
        data.push(pixel.alpha());
    }

    (
        Arc::new(ColorPageBitmap {
            width,
            height,
            data,
        }),
        image_count,
        image_surface,
    )
}

#[cfg(feature = "vello-cpu")]
fn vello_backend_requested() -> bool {
    // A build with the `vello-cpu` feature defaults to the vello backend, so a
    // dedicated device module works without setting an environment variable.
    // Set `CRE_PAINT_BACKEND=tiny` to fall back to tiny-skia at runtime.
    match std::env::var("CRE_PAINT_BACKEND") {
        Ok(value) => value.eq_ignore_ascii_case("vello"),
        Err(_) => true,
    }
}

#[cfg(feature = "vello-cpu")]
fn vello_paint_ref(paint: &Paint) -> anyrender::PaintRef<'_> {
    match paint {
        Paint::Solid(color) => anyrender::Paint::Solid(*color),
        Paint::Gradient(gradient) => anyrender::Paint::Gradient(gradient),
        Paint::Image(image) => anyrender::Paint::Image(image.as_ref()),
        Paint::Resource(id) => anyrender::Paint::Resource(*id),
        Paint::Custom(custom) => anyrender::Paint::Custom(custom.as_ref()),
        Paint::Pattern(pattern) => anyrender::Paint::Pattern(pattern),
    }
}

#[cfg(feature = "vello-cpu")]
fn replay_scene(
    painter: &mut anyrender_vello_cpu::VelloCpuScenePainter,
    scene: &Scene,
    scene_transform: Affine,
) {
    use anyrender::PaintScene as _;
    for command in &scene.commands {
        match command {
            RenderCommand::PushLayer(cmd) => painter.push_layer(
                cmd.fill,
                cmd.blend,
                cmd.alpha,
                scene_transform * cmd.transform,
                &cmd.clip,
                cmd.filter.clone(),
                cmd.backdrop_filter.clone(),
            ),
            RenderCommand::PushClipLayer(cmd) => {
                painter.push_clip_layer(cmd.fill, scene_transform * cmd.transform, &cmd.clip);
            }
            RenderCommand::PushMaskLayer(cmd) => painter.push_mask_layer(
                cmd.fill,
                cmd.mode,
                scene_transform * cmd.transform,
                &cmd.clip,
            ),
            RenderCommand::PopLayer => painter.pop_layer(),
            RenderCommand::Stroke(cmd) => painter.stroke(
                &cmd.style,
                scene_transform * cmd.transform,
                vello_paint_ref(&cmd.brush),
                cmd.brush_transform,
                &cmd.shape,
                cmd.anti_aliasing,
            ),
            RenderCommand::Fill(cmd) => painter.fill(
                cmd.fill,
                scene_transform * cmd.transform,
                vello_paint_ref(&cmd.brush),
                cmd.brush_transform,
                &cmd.shape,
                cmd.anti_aliasing,
            ),
            RenderCommand::GlyphRun(cmd) => painter.draw_glyphs(
                &cmd.font_data,
                cmd.font_size,
                cmd.pixel_snap,
                &cmd.normalized_coords,
                cmd.embolden,
                &cmd.style,
                vello_paint_ref(&cmd.brush),
                cmd.brush_alpha,
                scene_transform * cmd.transform,
                cmd.glyph_transform,
                cmd.glyphs.iter().copied(),
                cmd.anti_aliasing,
            ),
            RenderCommand::BoxShadow(cmd) => painter.draw_box_shadow(
                scene_transform * cmd.transform,
                &cmd.box_shape,
                cmd.offset,
                cmd.spread,
                cmd.std_dev,
                cmd.color,
                cmd.kind,
            ),
        }
    }
}

#[cfg(feature = "vello-cpu")]
#[allow(clippy::too_many_arguments)]
fn prepare_vello_scene(
    scene: &Scene,
    width: u32,
    height: u32,
    page_top: f32,
    clip_left: f32,
    clip_right: f32,
    clip_top: f32,
    clip_bottom: f32,
    background: u32,
) -> (vello_cpu::Pixmap, usize, usize) {
    use anyrender::PaintScene as _;
    let mut painter = anyrender_vello_cpu::VelloCpuScenePainter::new(width as u16, height as u16);
    let bg = peniko::Color::from_rgba8(
        ((background >> 16) & 0xff) as u8,
        ((background >> 8) & 0xff) as u8,
        (background & 0xff) as u8,
        0xff,
    );
    painter.fill(
        AnyFill::NonZero,
        Affine::IDENTITY,
        bg,
        None,
        &kurbo::Rect::new(0.0, 0.0, width as f64, height as f64),
        anyrender::AntiAliasing::Enabled,
    );
    let page_transform = Affine::translate((0.0, -page_top as f64));
    let local_top = (clip_top - page_top).clamp(0.0, height as f32);
    let local_bottom = (clip_bottom - page_top).clamp(0.0, height as f32);
    let clip = kurbo::Rect::new(
        clip_left as f64,
        local_top as f64,
        clip_right as f64,
        local_bottom as f64,
    );
    painter.push_clip_layer(AnyFill::NonZero, Affine::IDENTITY, &clip);
    replay_scene(&mut painter, scene, page_transform);
    painter.pop_layer();
    let (image_count, image_surface) = image_draw_stats(
        scene,
        width,
        height,
        page_transform,
        local_top,
        local_bottom,
    );
    (painter.finish(), image_count, image_surface)
}

#[cfg(feature = "vello-cpu")]
#[allow(clippy::too_many_arguments)]
fn render_page_vello(
    scene: &Scene,
    width: u32,
    height: u32,
    page_top: f32,
    clip_left: f32,
    clip_right: f32,
    clip_top: f32,
    clip_bottom: f32,
    background: u32,
) -> (Arc<PageBitmap>, usize, usize) {
    let (pixmap, image_count, image_surface) = prepare_vello_scene(
        scene,
        width,
        height,
        page_top,
        clip_left,
        clip_right,
        clip_top,
        clip_bottom,
        background,
    );
    let mut data = Vec::with_capacity((width * height) as usize);
    for pixel in pixmap.data() {
        let a = pixel.a as u32;
        let r = pixel.r as u32;
        let g = pixel.g as u32;
        let b = pixel.b as u32;
        let luma = (r * 299 + g * 587 + b * 114) / 1000;
        data.push(((luma * a + 255 * (255 - a)) / 255) as u8);
    }
    (
        Arc::new(PageBitmap {
            width,
            height,
            data,
        }),
        image_count,
        image_surface,
    )
}

#[cfg(feature = "vello-cpu")]
#[allow(clippy::too_many_arguments)]
fn render_page_rgba_vello(
    scene: &Scene,
    width: u32,
    height: u32,
    page_top: f32,
    clip_left: f32,
    clip_right: f32,
    clip_top: f32,
    clip_bottom: f32,
    background: u32,
) -> (Arc<ColorPageBitmap>, usize, usize) {
    let (pixmap, image_count, image_surface) = prepare_vello_scene(
        scene,
        width,
        height,
        page_top,
        clip_left,
        clip_right,
        clip_top,
        clip_bottom,
        background,
    );
    let mut data = Vec::with_capacity((width * height * 4) as usize);
    for pixel in pixmap.data() {
        data.extend_from_slice(&[pixel.r, pixel.g, pixel.b, pixel.a]);
    }
    (
        Arc::new(ColorPageBitmap {
            width,
            height,
            data,
        }),
        image_count,
        image_surface,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::images as super_images;
    use crate::images::{
        blend_pixel_data, downscale_premultiplied, sample_image, sample_image_fixed,
    };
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
        let font_path = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf";
        if !Path::new(font_path).exists() {
            eprintln!("skipping: missing test font {font_path}");
            return;
        }
        let font =
            peniko::FontData::new(std::fs::read(font_path).expect("read test font").into(), 0);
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
            &NonUniformRoundedRect::new(
                kurbo::Rect::new(50.0, 50.0, 70.0, 70.0),
                Default::default(),
            ),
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
}

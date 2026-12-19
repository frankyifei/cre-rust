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
pub(crate) mod test_support {
    use std::path::{Path, PathBuf};

    /// A font bundled under the workspace `fixtures/fonts` directory.
    pub(crate) fn font(name: &str) -> PathBuf {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/fonts")
            .join(name);
        assert!(
            path.exists(),
            "missing required test font: {} (run tests from a full checkout)",
            path.display()
        );
        path
    }
}

#[cfg(test)]
mod tests;

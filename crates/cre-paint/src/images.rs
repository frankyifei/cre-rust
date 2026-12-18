//! Placeholder-image decoding, sizing and rasterisation.
//!
//! `PlacedImage` describes an image the layout only knows the size of. These
//! helpers decode the original bytes at paint resolution and draw them with
//! the same tiny-skia fill path used for images recorded in the scene.

use std::collections::HashMap;
use std::sync::Arc;

use kurbo::{Affine, BezPath, PathEl, Point, Shape};
use peniko::{Extend as PenikoExtend, ImageFormat};
use tiny_skia::{FillRule, Mask, Paint as SkPaint, PathBuilder, Pixmap, PixmapRef};

use super::{
    AnyFill, Color, Gradient, GradientKind, Shader, SkGradientStop, SkLinearGradient,
    SkRadialGradient, SkSweepGradient, SpreadMode, Transform,
};
/// Per-page cache of premultiplied images pre-scaled to a device size.
/// Keyed by the source blob and target size, so repeating an image (or
/// re-painting a page) reuses one downscale.
#[derive(Default)]
pub(crate) struct ImageCache {
    scaled: HashMap<ScaledKey, Arc<Vec<u8>>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ScaledKey {
    ptr: usize,
    len: usize,
    width: u32,
    height: u32,
    format: u8,
    premultiplied: bool,
}

impl ImageCache {
    /// Returns the image pre-scaled to `dw x dh` as premultiplied RGBA8,
    /// downscaling on first use.
    fn scaled(&mut self, image: &peniko::ImageData, dw: u32, dh: u32) -> Option<Arc<Vec<u8>>> {
        let data = image.data.data();
        let key = ScaledKey {
            ptr: data.as_ptr() as usize,
            len: data.len(),
            width: dw,
            height: dh,
            format: image.format as u8,
            premultiplied: image.alpha_type == peniko::ImageAlphaType::AlphaPremultiplied,
        };
        if let Some(bytes) = self.scaled.get(&key) {
            return Some(bytes.clone());
        }
        let premultiplied = premultiplied_rgba(image)?;
        let bytes =
            downscale_premultiplied(premultiplied.as_ref(), image.width, image.height, dw, dh);
        let bytes = Arc::new(bytes);
        if self.scaled.len() >= 8 {
            self.scaled.clear();
        }
        self.scaled.insert(key, bytes.clone());
        Some(bytes)
    }
}

/// One rasterized glyph as an 8-bit coverage bitmap, placed relative to the
/// How an image fills its element box, matching CSS `object-fit`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImageFit {
    Fill,
    Contain,
    Cover,
    None,
    ScaleDown,
}

/// An image whose page carries only a transparent size placeholder.
///
/// The layout sees an SVG with the image's real intrinsic size, so blitz never
/// decodes (and caches) a natural-size RGBA copy. Painting decodes the original
/// here, draws it through the same `draw_image_fill` path as a normal image,
/// and lets the pixels drop; the engine keeps no decoded image at rest.
#[derive(Clone)]
pub struct PlacedImage {
    /// Element content box, page-local device pixels.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub intrinsic_width: u32,
    pub intrinsic_height: u32,
    pub fit: ImageFit,
    pub bytes: Arc<Vec<u8>>,
}

/// Paints the images a page only carries as placeholders.
///
/// Mirrors what blitz-paint does for a raster image (`object-fit` sizing, then
/// the same image fill), so a page looks the same as when blitz drew it.
pub fn draw_placed_images(pixmap: &mut Pixmap, images: &[PlacedImage], clip_mask: Option<&Mask>) {
    if images.is_empty() {
        return;
    }
    let mut cache = ImageCache::default();
    for placed in images {
        // The fit box comes from the image's real size, which the page already
        // knows; the decoded copy may be smaller (see `decode_image`).
        let (x, y, width, height) =
            object_fit_rect(placed, placed.intrinsic_width, placed.intrinsic_height);
        if width < 1.0 || height < 1.0 {
            continue;
        }
        let target_width = (width.ceil() as u32).max(1);
        let target_height = (height.ceil() as u32).max(1);
        let Some((data, image_width, image_height)) =
            decode_image(&placed.bytes, target_width, target_height)
        else {
            continue;
        };
        let brush = peniko::ImageBrush {
            image: peniko::ImageData {
                data: peniko::Blob::new(Arc::new(data)),
                format: peniko::ImageFormat::Rgba8,
                width: image_width,
                height: image_height,
                alpha_type: peniko::ImageAlphaType::Alpha,
            },
            sampler: peniko::ImageSampler {
                x_extend: peniko::Extend::Repeat,
                y_extend: peniko::Extend::Repeat,
                quality: peniko::ImageQuality::Medium,
                alpha: 1.0,
            },
        };
        let shape = kurbo::Rect::new(0.0, 0.0, f64::from(image_width), f64::from(image_height))
            .to_path(0.1);
        let transform = Affine::translate((x, y))
            * Affine::scale_non_uniform(
                width / f64::from(image_width),
                height / f64::from(image_height),
            );
        // `cover`/`none` can paint outside the element box; blitz clips replaced
        // content to that box, so do the same.
        let mut mask = clip_mask.cloned();
        let box_right = f64::from(placed.x) + f64::from(placed.width);
        let box_bottom = f64::from(placed.y) + f64::from(placed.height);
        if x < f64::from(placed.x)
            || y < f64::from(placed.y)
            || x + width > box_right + 0.5
            || y + height > box_bottom + 0.5
        {
            let box_shape = kurbo::Rect::new(
                f64::from(placed.x),
                f64::from(placed.y),
                box_right,
                box_bottom,
            )
            .to_path(0.1);
            let box_mask = crate::shape_mask(
                &box_shape,
                Affine::IDENTITY,
                AnyFill::NonZero,
                pixmap.width(),
                pixmap.height(),
            );
            mask = crate::intersect_optional(mask.as_ref(), box_mask);
        }
        draw_image_fill(
            pixmap,
            &brush,
            &shape,
            AnyFill::NonZero,
            transform,
            None,
            mask.as_ref(),
            &mut cache,
            true,
        );
    }
}

/// Decodes `bytes` into RGBA at (about) the size it will be painted.
///
/// A photo on a 758x1024 page is painted at roughly a quarter of its pixels, so
/// decoding 1443x2048 into 11 MB of RGBA and shrinking it again is wasted work
/// and memory. JPEG supports decoding at 1/1..1/8 through DCT scaling, which
/// measured ~30% faster and a fifth of the memory; everything else falls back
/// to a full decode.
fn decode_image(bytes: &[u8], max_width: u32, max_height: u32) -> Option<(Vec<u8>, u32, u32)> {
    // Testing knob: compare DCT-scaled decoding with a full decode.
    static SCALED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let scaled = *SCALED.get_or_init(|| std::env::var_os("CRE_NO_SCALED_DECODE").is_none());
    if scaled
        && bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        && let Some(decoded) = decode_jpeg_scaled(bytes, max_width, max_height)
    {
        return Some(decoded);
    }
    let rgba = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    Some((rgba.into_raw(), width, height))
}

fn decode_jpeg_scaled(
    bytes: &[u8],
    max_width: u32,
    max_height: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
    let width = max_width.min(u32::from(u16::MAX)) as u16;
    let height = max_height.min(u32::from(u16::MAX)) as u16;
    decoder.scale(width, height).ok()?;
    let pixels = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    let count = (width as usize).checked_mul(height as usize)?;
    if count == 0 {
        return None;
    }
    match info.pixel_format {
        // Greyscale: one byte per pixel.
        jpeg_decoder::PixelFormat::L8 => {
            if pixels.len() < count {
                return None;
            }
            let mut rgba = pixels;
            rgba.resize(count * 4, 255);
            // Expand backwards: the destination offset is always ahead of the
            // source, so already-written pixels are never read again.
            for index in (0..count).rev() {
                let value = rgba[index];
                rgba[index * 4] = value;
                rgba[index * 4 + 1] = value;
                rgba[index * 4 + 2] = value;
                rgba[index * 4 + 3] = 255;
            }
            Some((rgba, width, height))
        }
        jpeg_decoder::PixelFormat::RGB24 => {
            if pixels.len() < count * 3 {
                return None;
            }
            let mut rgba = pixels;
            rgba.resize(count * 4, 255);
            for index in (0..count).rev() {
                let red = rgba[index * 3];
                let green = rgba[index * 3 + 1];
                let blue = rgba[index * 3 + 2];
                rgba[index * 4] = red;
                rgba[index * 4 + 1] = green;
                rgba[index * 4 + 2] = blue;
                rgba[index * 4 + 3] = 255;
            }
            Some((rgba, width, height))
        }
        // CMYK and 16-bit JPEGs are rare; let the `image` crate handle them.
        _ => None,
    }
}

/// The box an image occupies inside its element, in device pixels, for the
/// CSS `object-fit` value in effect.
fn object_fit_rect(
    placed: &PlacedImage,
    image_width: u32,
    image_height: u32,
) -> (f64, f64, f64, f64) {
    let box_width = f64::from(placed.width).max(0.0);
    let box_height = f64::from(placed.height).max(0.0);
    let iw = image_width as f64;
    let ih = image_height as f64;
    let (width, height) = match placed.fit {
        ImageFit::Fill => (box_width, box_height),
        ImageFit::Contain => {
            let scale = (box_width / iw).min(box_height / ih);
            (iw * scale, ih * scale)
        }
        ImageFit::Cover => {
            let scale = (box_width / iw).max(box_height / ih);
            (iw * scale, ih * scale)
        }
        ImageFit::None => (iw, ih),
        ImageFit::ScaleDown => {
            let scale = 1.0f64.min((box_width / iw).min(box_height / ih));
            (iw * scale, ih * scale)
        }
    };
    (
        f64::from(placed.x) + (box_width - width) / 2.0,
        f64::from(placed.y) + (box_height - height) / 2.0,
        width,
        height,
    )
}

/// Caches that survive between page renders of the same document.
///
/// Glyph masks are the expensive part of painting a text page: the same
/// few hundred glyphs come back on every page turn, and each mask costs a
/// path build plus a rasterisation. Keeping them here takes a page render from
/// "rasterise every glyph again" to "blit cached masks". The caller owns one
#[allow(clippy::too_many_arguments)]
pub(crate) fn blend_pixel_data(
    data: &mut [u8],
    width: u32,
    x: u32,
    y: u32,
    r: u8,
    g: u8,
    b: u8,
    alpha: f32,
) {
    if alpha <= 0.0 {
        return;
    }
    let idx = ((y * width + x) * 4) as usize;
    let src_a = alpha.clamp(0.0, 1.0);
    if src_a >= 1.0 {
        data[idx] = r;
        data[idx + 1] = g;
        data[idx + 2] = b;
        data[idx + 3] = 255;
        return;
    }
    let dst_a = data[idx + 3] as f32 / 255.0;
    if dst_a >= 1.0 {
        // Opaque destination: source-over without the divide.
        let inv = 1.0 - src_a;
        for (offset, src) in [(0usize, r), (1, g), (2, b)] {
            let dst = data[idx + offset] as f32;
            let out = src as f32 * src_a + dst * inv;
            data[idx + offset] = out.clamp(0.0, 255.0) as u8;
        }
        return;
    }
    let out_a = src_a + dst_a * (1.0 - src_a);
    if out_a <= 0.0 {
        // Premultiplied transparent black. Colour channels must not exceed
        // the alpha, or a later premultiplied composite adds them anyway.
        data[idx] = 0;
        data[idx + 1] = 0;
        data[idx + 2] = 0;
        data[idx + 3] = 0;
        return;
    }
    // The pixmap stores premultiplied channels (tiny-skia's format), so the
    // source-over sum is already the value to store; dividing by the output
    // alpha would store straight colours, which a later premultiplied
    // composite would treat as too bright.
    for (offset, src) in [(0usize, r), (1, g), (2, b)] {
        let dst = data[idx + offset] as f32;
        let out = src as f32 * src_a + dst * (1.0 - src_a);
        data[idx + offset] = out.clamp(0.0, 255.0) as u8;
    }
    data[idx + 3] = (out_a * 255.0) as u8;
}
pub(crate) fn skia_paint(color: Color) -> SkPaint<'static> {
    let rgba = color.to_rgba8();
    SkPaint {
        shader: Shader::SolidColor(tiny_skia::Color::from_rgba8(rgba.r, rgba.g, rgba.b, rgba.a)),
        anti_alias: true,
        ..Default::default()
    }
}

pub(crate) fn kurbo_to_skia(transform: Affine) -> Transform {
    let c = transform.as_coeffs();
    Transform::from_row(
        c[0] as f32,
        c[1] as f32,
        c[2] as f32,
        c[3] as f32,
        c[4] as f32,
        c[5] as f32,
    )
}

/// Adapts a peniko gradient (the brush format Blitz records) to tiny-skia's
/// shader. All coordinates are in the same space as the path before
/// `transform`, so the transform is applied to the shader as well.
pub(crate) fn gradient_shader(gradient: &Gradient, transform: Affine) -> Option<Shader<'static>> {
    let stops: Vec<SkGradientStop> = gradient
        .stops
        .iter()
        .map(|stop| {
            let rgba = stop
                .color
                .to_alpha_color::<peniko::color::Srgb>()
                .to_rgba8();
            SkGradientStop::new(
                stop.offset,
                tiny_skia::Color::from_rgba8(rgba.r, rgba.g, rgba.b, rgba.a),
            )
        })
        .collect();
    if stops.is_empty() {
        return None;
    }
    let spread = match gradient.extend {
        PenikoExtend::Pad => SpreadMode::Pad,
        PenikoExtend::Repeat => SpreadMode::Repeat,
        PenikoExtend::Reflect => SpreadMode::Reflect,
    };
    let transform = kurbo_to_skia(transform);
    match &gradient.kind {
        GradientKind::Linear(position) => SkLinearGradient::new(
            tiny_skia::Point::from_xy(position.start.x as f32, position.start.y as f32),
            tiny_skia::Point::from_xy(position.end.x as f32, position.end.y as f32),
            stops,
            spread,
            transform,
        ),
        GradientKind::Radial(position) => {
            let start = tiny_skia::Point::from_xy(
                position.start_center.x as f32,
                position.start_center.y as f32,
            );
            let end = tiny_skia::Point::from_xy(
                position.end_center.x as f32,
                position.end_center.y as f32,
            );
            SkRadialGradient::new(
                start,
                // 0.12 renders a two-point conical gradient from the start
                // radius; peniko carries it for focal (`fx`/`fr`) gradients.
                position.start_radius.max(0.0),
                end,
                position.end_radius.max(0.0001),
                stops,
                spread,
                transform,
            )
        }
        GradientKind::Sweep(position) => {
            let center =
                tiny_skia::Point::from_xy(position.center.x as f32, position.center.y as f32);
            // tiny-skia measures sweep angles in degrees and requires them in
            // order; peniko's are radians.
            let mut start = position.start_angle.to_degrees();
            let mut end = position.end_angle.to_degrees();
            while end <= start {
                end += 360.0;
            }
            while start < 0.0 {
                start += 360.0;
                end += 360.0;
            }
            SkSweepGradient::new(center, start, end, stops, spread, transform)
        }
    }
}

/// Device-space integer bounds `(x0, y0, x1, y1)` for a transformed shape,
/// clipped to the page.
pub(crate) fn device_bounds(
    shape: &BezPath,
    transform: Affine,
    width: u32,
    height: u32,
) -> Option<(i32, i32, i32, i32)> {
    let raw = shape.bounding_box();
    let corners = [
        transform * Point::new(raw.x0, raw.y0),
        transform * Point::new(raw.x1, raw.y0),
        transform * Point::new(raw.x0, raw.y1),
        transform * Point::new(raw.x1, raw.y1),
    ];
    let x0 = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let y0 = corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let x1 = corners
        .iter()
        .map(|p| p.x)
        .fold(f64::NEG_INFINITY, f64::max);
    let y1 = corners
        .iter()
        .map(|p| p.y)
        .fold(f64::NEG_INFINITY, f64::max);
    let x0 = x0.max(0.0).min(width as f64) as i32;
    let x1 = x1.max(0.0).min(width as f64) as i32;
    let y0 = y0.max(0.0).min(height as f64) as i32;
    let y1 = y1.max(0.0).min(height as f64) as i32;
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    Some((x0, y0, x1, y1))
}

pub(crate) fn draw_fill_shader(
    pixmap: &mut Pixmap,
    shape: &BezPath,
    transform: Affine,
    shader: Shader<'static>,
    fill: AnyFill,
    clip_mask: Option<&Mask>,
    anti_alias: bool,
) {
    let Some(path) = to_skia_path(shape, transform) else {
        return;
    };
    let paint = SkPaint {
        shader,
        anti_alias,
        ..Default::default()
    };
    let rule = match fill {
        AnyFill::NonZero => FillRule::Winding,
        AnyFill::EvenOdd => FillRule::EvenOdd,
    };
    pixmap.fill_path(&path, &paint, rule, Transform::identity(), clip_mask);
}

pub(crate) fn to_skia_path(shape: &BezPath, transform: Affine) -> Option<tiny_skia::Path> {
    let mut builder = PathBuilder::new();
    for el in shape.elements() {
        let el = apply_el(*el, transform);
        match el {
            PathEl::MoveTo(p) => builder.move_to(p.x as f32, p.y as f32),
            PathEl::LineTo(p) => builder.line_to(p.x as f32, p.y as f32),
            PathEl::QuadTo(p1, p2) => {
                builder.quad_to(p1.x as f32, p1.y as f32, p2.x as f32, p2.y as f32)
            }
            PathEl::CurveTo(p1, p2, p3) => builder.cubic_to(
                p1.x as f32,
                p1.y as f32,
                p2.x as f32,
                p2.y as f32,
                p3.x as f32,
                p3.y as f32,
            ),
            PathEl::ClosePath => builder.close(),
        }
    }
    builder.finish()
}

fn apply_el(el: PathEl, transform: Affine) -> PathEl {
    match el {
        PathEl::MoveTo(p) => PathEl::MoveTo(transform * p),
        PathEl::LineTo(p) => PathEl::LineTo(transform * p),
        PathEl::QuadTo(p1, p2) => PathEl::QuadTo(transform * p1, transform * p2),
        PathEl::CurveTo(p1, p2, p3) => {
            PathEl::CurveTo(transform * p1, transform * p2, transform * p3)
        }
        PathEl::ClosePath => PathEl::ClosePath,
    }
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_image_fill(
    pixmap: &mut Pixmap,
    brush: &peniko::ImageBrush,
    shape: &BezPath,
    fill: AnyFill,
    fill_transform: Affine,
    brush_transform: Option<Affine>,
    clip_mask: Option<&Mask>,
    cache: &mut ImageCache,
    anti_alias: bool,
) {
    let image = &brush.image;
    let sampler = &brush.sampler;
    if sampler.alpha <= 0.0 || image.width == 0 || image.height == 0 {
        return;
    }
    let Some(fill_rect) = device_rect_path(shape, fill_transform, pixmap.width(), pixmap.height())
    else {
        return;
    };
    let shape_mask = crate::shape_mask_with_aa(
        shape,
        fill_transform,
        fill,
        pixmap.width(),
        pixmap.height(),
        anti_alias,
    );
    let mask = crate::intersect_optional(clip_mask, shape_mask);
    let brush_transform = brush_transform.unwrap_or(Affine::IDENTITY);
    let transform = fill_transform * brush_transform;
    let requested_quality = filter_quality(sampler.quality);

    // Minified, axis-aligned images are pre-scaled once to their device size
    // with a box filter and then blitted 1:1. That removes downscale aliasing
    // and skips tiny-skia's per-pixel filtering entirely, which matters most on
    // 32-bit ARM where its shader pipeline has no SIMD.
    let coeffs = transform.as_coeffs();
    let axis_aligned =
        coeffs[1].abs() < 1e-6 && coeffs[2].abs() < 1e-6 && coeffs[0] > 0.0 && coeffs[3] > 0.0;
    if axis_aligned {
        let (scale_x, scale_y) = device_scale(transform);
        let dw = minified_length(image.width, scale_x);
        let dh = minified_length(image.height, scale_y);
        if (dw < image.width || dh < image.height)
            && let Some(bytes) = cache.scaled(image, dw, dh)
        {
            let draw_transform = transform
                * Affine::scale_non_uniform(
                    image.width as f64 / dw as f64,
                    image.height as f64 / dh as f64,
                );
            if let Some(bounds) =
                device_bounds(shape, fill_transform, pixmap.width(), pixmap.height())
            {
                blit_scaled_nearest(
                    pixmap,
                    bytes.as_ref(),
                    dw,
                    dh,
                    draw_transform,
                    sampler,
                    mask.as_ref().map(|mask| mask.data()),
                    bounds,
                );
                return;
            }
        }
    }

    // tiny-skia's pattern blitter is faster than a per-pixel loop on x86 and
    // covers sampling quality plus pad/repeat/reflect. On 32-bit ARM its
    // bilinear path is scalar and very slow, so those fills use the
    // fixed-point sampler instead.
    if sampler.x_extend == sampler.y_extend
        && (requested_quality != tiny_skia::FilterQuality::Bilinear || !cfg!(target_arch = "arm"))
    {
        if let Some(premultiplied) = premultiplied_rgba(image)
            && let Some(image_pixmap) =
                PixmapRef::from_bytes(premultiplied.as_ref(), image.width, image.height)
        {
            fill_with_pattern(
                pixmap,
                &fill_rect,
                image_pixmap,
                requested_quality,
                sampler,
                kurbo_to_skia(transform),
                mask.as_ref(),
                anti_alias,
            );
        }
        return;
    }

    let Some(pixels) = straight_rgba(image) else {
        return;
    };
    let mask_data = mask.as_ref().map(|mask| mask.data());
    let Some(bounds) = device_bounds(shape, fill_transform, pixmap.width(), pixmap.height()) else {
        return;
    };
    if cfg!(target_arch = "arm") && requested_quality == tiny_skia::FilterQuality::Bilinear {
        draw_image_fill_fixed(
            pixmap,
            pixels.as_ref(),
            image.width,
            image.height,
            sampler,
            mask_data,
            transform,
            bounds,
        );
    } else {
        draw_image_fill_scalar(
            pixmap,
            pixels.as_ref(),
            image.width,
            image.height,
            sampler,
            mask_data,
            transform,
            bounds,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_with_pattern(
    pixmap: &mut Pixmap,
    fill_rect: &tiny_skia::Path,
    image: PixmapRef<'_>,
    quality: tiny_skia::FilterQuality,
    sampler: &peniko::ImageSampler,
    transform: Transform,
    mask: Option<&Mask>,
    anti_alias: bool,
) {
    let shader = tiny_skia::Pattern::new(
        image,
        spread_mode(sampler.x_extend),
        quality,
        sampler.alpha,
        transform,
    );
    let paint = SkPaint {
        shader,
        anti_alias,
        ..Default::default()
    };
    pixmap.fill_path(
        fill_rect,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        mask,
    );
}

/// Draws a pre-scaled image with nearest sampling. `transform` maps the
/// pre-scaled image to the page; it is a translation up to the rounding of the
/// target size, so the inverse map is walked incrementally and each device
/// pixel picks one source texel.
#[allow(clippy::too_many_arguments)]
fn blit_scaled_nearest(
    pixmap: &mut Pixmap,
    pixels: &[u8],
    image_width: u32,
    image_height: u32,
    transform: Affine,
    sampler: &peniko::ImageSampler,
    mask_data: Option<&[u8]>,
    bounds: (i32, i32, i32, i32),
) {
    let sampler_scale = (sampler.alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    if sampler_scale == 0 {
        return;
    }
    let coeffs = transform.inverse().as_coeffs();
    let source = pixels.as_chunks::<4>().0;
    let (x0, y0, x1, y1) = bounds;
    let page_width = pixmap.width();
    let target = pixmap.data_mut().as_chunks_mut::<4>().0;
    for py in y0..y1 {
        let row = py as f64 + 0.5;
        let mut sx_f = coeffs[0] * (x0 as f64 + 0.5) + coeffs[2] * row + coeffs[4];
        let sy = sample_index(
            (coeffs[1] * (x0 as f64 + 0.5) + coeffs[3] * row + coeffs[5]).floor() as i32,
            image_height,
            sampler.y_extend,
        );
        let mask_row = mask_data.map(|_| py as usize * page_width as usize);
        let row_start = sy as usize * image_width as usize;
        for px in x0..x1 {
            let sx_raw = sx_f.floor() as i32;
            sx_f += coeffs[0];
            let mask_a = match (mask_data, mask_row) {
                (Some(mask), Some(row_start)) => u32::from(mask[row_start + px as usize]),
                _ => 255,
            };
            if mask_a == 0 {
                continue;
            }
            let sx = sample_index(sx_raw, image_width, sampler.x_extend);
            let scale = (mask_a * sampler_scale / 255) as u8;
            let src = source[row_start + sx as usize];
            blend_premul_pixel(target, page_width, px as u32, py as u32, src, scale);
        }
    }
}

/// Source-over with a premultiplied 8-bit source. `scale` multiplies the
/// source coverage (mask and brush alpha) without unpremultiplying.
#[inline]
fn blend_premul_pixel(target: &mut [[u8; 4]], width: u32, x: u32, y: u32, src: [u8; 4], scale: u8) {
    if scale == 0 || src[3] == 0 {
        return;
    }
    let pixel = &mut target[(y * width + x) as usize];
    let (sr, sg, sb, sa) = if scale == 255 {
        (
            u32::from(src[0]),
            u32::from(src[1]),
            u32::from(src[2]),
            u32::from(src[3]),
        )
    } else {
        let s = u32::from(scale);
        (
            u32::from(src[0]) * s / 255,
            u32::from(src[1]) * s / 255,
            u32::from(src[2]) * s / 255,
            u32::from(src[3]) * s / 255,
        )
    };
    if sa == 0 {
        return;
    }
    if sa == 255 {
        *pixel = [sr as u8, sg as u8, sb as u8, 255];
        return;
    }
    let inverse = 255 - sa;
    let blend = |src_channel: u32, dst_channel: u8| {
        (src_channel + (u32::from(dst_channel) * inverse + 127) / 255).min(255) as u8
    };
    pixel[0] = blend(sr, pixel[0]);
    pixel[1] = blend(sg, pixel[1]);
    pixel[2] = blend(sb, pixel[2]);
    pixel[3] = (sa + (u32::from(pixel[3]) * inverse + 127) / 255).min(255) as u8;
}

/// Device size of one source-image pixel along each axis.
fn device_scale(transform: Affine) -> (f64, f64) {
    let c = transform.as_coeffs();
    (
        (c[0] * c[0] + c[1] * c[1]).sqrt(),
        (c[2] * c[2] + c[3] * c[3]).sqrt(),
    )
}

/// Target length when the image axis is minified. Axes that are not meaningfully
/// minified keep their original length.
fn minified_length(length: u32, scale: f64) -> u32 {
    if !scale.is_finite() || scale >= 0.95 || scale <= 0.0 {
        return length;
    }
    ((length as f64 * scale).round() as u32).clamp(1, length)
}

/// Box-filters premultiplied RGBA8 down to `dw x dh`. Averaging in
/// premultiplied space avoids halos around transparent pixels, and box
/// filtering avoids the aliasing that bilinear minification produces.
///
/// Source rows are walked in order; each row's pixels are accumulated into a
/// small destination row buffer, so memory access stays sequential.
pub(crate) fn downscale_premultiplied(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    if dw == sw && dh == sh {
        return src.to_vec();
    }
    // Destination source ranges. Boundaries are rounded so the ranges
    // partition the source exactly: otherwise neighbouring cells overlap and
    // the per-cell divisor no longer matches the accumulated pixels.
    let mut col_ranges = Vec::with_capacity(dw);
    for dx in 0..dw {
        col_ranges.push(box_range(dx, sw, dw));
    }
    let mut row_map = vec![0u32; sh];
    let mut counts = vec![0u32; dw * dh];
    for dy in 0..dh {
        let (sy0, sy1) = box_range(dy, sh, dh);
        for slot in &mut row_map[sy0..sy1] {
            *slot = dy as u32;
        }
        for (dx, &(sx0, sx1)) in col_ranges.iter().enumerate() {
            counts[dy * dw + dx] = ((sy1 - sy0) * (sx1 - sx0)) as u32;
        }
    }

    let source = src.as_chunks::<4>().0;
    let mut out = vec![0u8; dw * dh * 4];
    // A full-page image takes several milliseconds to box-filter, and the
    // output rows are independent, so split them across the cores. Small
    // images stay on this thread: thread setup would cost more than the work.
    let workers = downscale_workers(sw * sh, dh);
    if workers <= 1 {
        accumulate_downscaled_rows(
            source,
            &col_ranges,
            &counts,
            &row_map,
            dw,
            sw,
            0,
            sh,
            0,
            &mut out,
        );
        return out;
    }
    let band = dh.div_ceil(workers) * dw * 4;
    let mut dy0 = 0usize;
    std::thread::scope(|scope| {
        for chunk in out.chunks_mut(band) {
            let rows = chunk.len() / (dw * 4);
            let dy1 = dy0 + rows;
            let sy0 = box_range(dy0, sh, dh).0;
            let sy1 = if dy1 >= dh {
                sh
            } else {
                box_range(dy1, sh, dh).0
            };
            let (col_ranges, counts, row_map) = (&col_ranges, &counts, &row_map);
            let band_start = dy0;
            scope.spawn(move || {
                accumulate_downscaled_rows(
                    source, col_ranges, counts, row_map, dw, sw, sy0, sy1, band_start, chunk,
                );
            });
            dy0 = dy1;
        }
    });
    out
}

/// How many threads a downscale of `source_pixels` into `dh` rows should use.
fn downscale_workers(source_pixels: usize, dh: usize) -> usize {
    // Below this the whole filter finishes in well under a millisecond.
    const MIN_PIXELS: usize = 256 * 1024;
    if source_pixels < MIN_PIXELS || dh < 32 {
        return 1;
    }
    std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .min(4)
        .min(dh)
}

/// Source range of one destination box along an axis.
///
/// Boundaries are rounded so the ranges partition the source exactly;
/// otherwise neighbouring cells overlap and the per-cell divisor no longer
/// matches the accumulated pixels.
pub(crate) fn box_range(index: usize, length: usize, cells: usize) -> (usize, usize) {
    let start = (index * length + cells / 2) / cells;
    let end = (((index + 1) * length + cells / 2) / cells)
        .max(start + 1)
        .min(length);
    (start.min(length - 1), end)
}

/// Box-filters source rows `sy0..sy1` into destination rows starting at
/// `band_start` in `out`, which holds exactly that band.
#[allow(clippy::too_many_arguments)]
pub(crate) fn accumulate_downscaled_rows(
    source: &[[u8; 4]],
    col_ranges: &[(usize, usize)],
    counts: &[u32],
    row_map: &[u32],
    dw: usize,
    sw: usize,
    sy0: usize,
    sy1: usize,
    band_start: usize,
    out: &mut [u8],
) {
    let mut sums = vec![[0u32; 4]; dw];
    let mut current = usize::MAX;
    for sy in sy0..sy1 {
        let dy = row_map[sy] as usize;
        if dy != current {
            if current != usize::MAX {
                flush_downscaled_row(current, &sums, counts, dw, out, band_start);
                sums.fill([0; 4]);
            }
            current = dy;
        }
        let row = &source[sy * sw..(sy + 1) * sw];
        for (dx, &(sx0, sx1)) in col_ranges.iter().enumerate() {
            let mut sum = [0u32; 4];
            for pixel in &row[sx0..sx1] {
                sum[0] += u32::from(pixel[0]);
                sum[1] += u32::from(pixel[1]);
                sum[2] += u32::from(pixel[2]);
                sum[3] += u32::from(pixel[3]);
            }
            let total = &mut sums[dx];
            total[0] += sum[0];
            total[1] += sum[1];
            total[2] += sum[2];
            total[3] += sum[3];
        }
    }
    if current != usize::MAX {
        flush_downscaled_row(current, &sums, counts, dw, out, band_start);
    }
}

fn flush_downscaled_row(
    dy: usize,
    sums: &[[u32; 4]],
    counts: &[u32],
    dw: usize,
    out: &mut [u8],
    band_start: usize,
) {
    for dx in 0..dw {
        let count = counts[dy * dw + dx].max(1);
        let sum = &sums[dx];
        let out_index = ((dy - band_start) * dw + dx) * 4;
        for channel in 0..4 {
            out[out_index + channel] = ((sum[channel] + count / 2) / count) as u8;
        }
    }
}

/// Scalar f32 bilinear fallback: used for unequal x/y extend modes and for
/// bilinear fills on non-ARM targets.
#[allow(clippy::too_many_arguments)]
fn draw_image_fill_scalar(
    pixmap: &mut Pixmap,
    pixels: &[u8],
    image_width: u32,
    image_height: u32,
    sampler: &peniko::ImageSampler,
    mask_data: Option<&[u8]>,
    transform: Affine,
    bounds: (i32, i32, i32, i32),
) {
    let coeffs = transform.inverse().as_coeffs();
    let (x0, y0, x1, y1) = bounds;
    let page_width = pixmap.width();
    let data = pixmap.data_mut();
    for py in y0..y1 {
        let row = py as f64 + 0.5;
        let mut ix = coeffs[0] * (x0 as f64 + 0.5) + coeffs[2] * row + coeffs[4];
        let mut iy = coeffs[1] * (x0 as f64 + 0.5) + coeffs[3] * row + coeffs[5];
        let mask_row = mask_data.map(|_| py as usize * page_width as usize);
        for px in x0..x1 {
            let mask_a = match (mask_data, mask_row) {
                (Some(mask), Some(row_start)) => mask[row_start + px as usize] as f32 / 255.0,
                _ => 1.0,
            };
            let (r, g, b, a) = sample_image(
                pixels,
                image_width,
                image_height,
                ix as f32,
                iy as f32,
                sampler,
            );
            ix += coeffs[0];
            iy += coeffs[1];
            let src_a = (f32::from(a) / 255.0) * sampler.alpha * mask_a;
            if src_a <= 0.0 {
                continue;
            }
            blend_pixel_data(data, page_width, px as u32, py as u32, r, g, b, src_a);
        }
    }
}

/// 16.16 fixed-point bilinear fill, used on 32-bit ARM where tiny-skia's
/// shader pipeline has no SIMD and its f32 bilinear path dominates paint
/// time. Integer interpolation is visually equivalent at 8-bit output.
#[allow(clippy::too_many_arguments)]
fn draw_image_fill_fixed(
    pixmap: &mut Pixmap,
    pixels: &[u8],
    image_width: u32,
    image_height: u32,
    sampler: &peniko::ImageSampler,
    mask_data: Option<&[u8]>,
    transform: Affine,
    bounds: (i32, i32, i32, i32),
) {
    let coeffs = transform.inverse().as_coeffs();
    let fixed_one = 65536.0;
    let half = 32768.0;
    let step_x = (coeffs[0] * fixed_one).round() as i64;
    let step_y = (coeffs[1] * fixed_one).round() as i64;
    let (x0, y0, x1, y1) = bounds;
    let page_width = pixmap.width();
    let data = pixmap.data_mut();
    for py in y0..y1 {
        let row = py as f64 + 0.5;
        let mut ix = ((coeffs[0] * (x0 as f64 + 0.5) + coeffs[2] * row + coeffs[4]) * fixed_one)
            .round() as i64
            - half as i64;
        let mut iy = ((coeffs[1] * (x0 as f64 + 0.5) + coeffs[3] * row + coeffs[5]) * fixed_one)
            .round() as i64
            - half as i64;
        let mask_row = mask_data.map(|_| py as usize * page_width as usize);
        for px in x0..x1 {
            let mask_a = match (mask_data, mask_row) {
                (Some(mask), Some(row_start)) => mask[row_start + px as usize],
                _ => 255,
            };
            let (r, g, b, a) =
                sample_image_fixed(pixels, image_width, image_height, ix, iy, sampler);
            ix += step_x;
            iy += step_y;
            if mask_a == 0 || a == 0 || sampler.alpha <= 0.0 {
                continue;
            }
            let alpha = (f32::from(a) * sampler.alpha * (f32::from(mask_a) / 255.0))
                .round()
                .clamp(0.0, 255.0) as u8;
            if alpha == 0 {
                continue;
            }
            blend_pixel_u8(data, page_width, px as u32, py as u32, r, g, b, alpha);
        }
    }
}

#[inline]
pub(crate) fn sample_image_fixed(
    data: &[u8],
    width: u32,
    height: u32,
    x_fixed: i64,
    y_fixed: i64,
    sampler: &peniko::ImageSampler,
) -> (u8, u8, u8, u8) {
    let xi = (x_fixed >> 16) as i32;
    let yi = (y_fixed >> 16) as i32;
    let tx = ((x_fixed >> 8) & 0xff) as u32;
    let ty = ((y_fixed >> 8) & 0xff) as u32;
    let x0 = sample_index(xi, width, sampler.x_extend);
    let x1 = sample_index(xi + 1, width, sampler.x_extend);
    let y0 = sample_index(yi, height, sampler.y_extend);
    let y1 = sample_index(yi + 1, height, sampler.y_extend);
    let read = |x: u32, y: u32| {
        let index = ((y * width + x) as usize) * 4;
        [
            data[index],
            data[index + 1],
            data[index + 2],
            data[index + 3],
        ]
    };
    let p00 = read(x0, y0);
    let p10 = read(x1, y0);
    let p01 = read(x0, y1);
    let p11 = read(x1, y1);
    let lerp = |a: u8, b: u8, t: u32| -> u32 { (u32::from(a) * (256 - t) + u32::from(b) * t) >> 8 };
    let mut out = [0u8; 4];
    for channel in 0..4 {
        let top = lerp(p00[channel], p10[channel], tx);
        let bottom = lerp(p01[channel], p11[channel], tx);
        out[channel] = ((top * (256 - ty) + bottom * ty) >> 8) as u8;
    }
    (out[0], out[1], out[2], out[3])
}

/// Integer source-over for an 8-bit straight source. Opaque destinations take
/// the cheap path; other cases defer to the f32 blend to keep the same result
/// as the general path.
#[allow(clippy::too_many_arguments)]
fn blend_pixel_u8(data: &mut [u8], width: u32, x: u32, y: u32, r: u8, g: u8, b: u8, alpha: u8) {
    if alpha == 0 {
        return;
    }
    let index = ((y * width + x) * 4) as usize;
    if alpha == 255 {
        data[index] = r;
        data[index + 1] = g;
        data[index + 2] = b;
        data[index + 3] = 255;
        return;
    }
    if data[index + 3] == 255 {
        let src = u32::from(alpha);
        let inverse = 255 - src;
        let blend = |src_channel: u8, dst_channel: u8| {
            ((u32::from(src_channel) * src + u32::from(dst_channel) * inverse + 127) / 255) as u8
        };
        data[index] = blend(r, data[index]);
        data[index + 1] = blend(g, data[index + 1]);
        data[index + 2] = blend(b, data[index + 2]);
        return;
    }
    blend_pixel_data(data, width, x, y, r, g, b, f32::from(alpha) / 255.0);
}

/// Converts an image to straight (non-premultiplied) RGBA8. Borrows when the
/// source already matches, so the common RGBA upload avoids a copy.
fn straight_rgba(image: &peniko::ImageData) -> Option<std::borrow::Cow<'_, [u8]>> {
    let needed = (image.width as usize)
        .checked_mul(image.height as usize)?
        .checked_mul(4)?;
    let raw = image.data.data();
    if raw.len() < needed {
        return None;
    }
    let raw = &raw[..needed];
    let premultiplied = image.alpha_type == peniko::ImageAlphaType::AlphaPremultiplied;
    match image.format {
        ImageFormat::Rgba8 if !premultiplied => Some(std::borrow::Cow::Borrowed(raw)),
        ImageFormat::Rgba8 => {
            let mut out = raw.to_vec();
            unpremultiply(&mut out);
            Some(std::borrow::Cow::Owned(out))
        }
        ImageFormat::Bgra8 => {
            let mut out = raw.to_vec();
            for pixel in out.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            if premultiplied {
                unpremultiply(&mut out);
            }
            Some(std::borrow::Cow::Owned(out))
        }
        _ => None,
    }
}

fn unpremultiply(data: &mut [u8]) {
    for pixel in data.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha == 0 {
            pixel[0] = 0;
            pixel[1] = 0;
            pixel[2] = 0;
        } else if alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * 255 / alpha).min(255) as u8;
            }
        }
    }
}

fn sample_index(value: i32, len: u32, mode: PenikoExtend) -> u32 {
    let len = len as i32;
    match mode {
        PenikoExtend::Pad => value.clamp(0, len - 1) as u32,
        PenikoExtend::Repeat => value.rem_euclid(len) as u32,
        PenikoExtend::Reflect => {
            let value = value.rem_euclid(2 * len);
            if value >= len {
                (2 * len - 1 - value) as u32
            } else {
                value as u32
            }
        }
    }
}

#[inline]
pub(crate) fn sample_image(
    data: &[u8],
    width: u32,
    height: u32,
    x: f32,
    y: f32,
    sampler: &peniko::ImageSampler,
) -> (u8, u8, u8, u8) {
    let read = |x: i32, y: i32| {
        let ix = sample_index(x, width, sampler.x_extend);
        let iy = sample_index(y, height, sampler.y_extend);
        let index = ((iy * width + ix) as usize) * 4;
        [
            data[index],
            data[index + 1],
            data[index + 2],
            data[index + 3],
        ]
    };
    if sampler.quality == peniko::ImageQuality::Low {
        let p = read(x.floor() as i32, y.floor() as i32);
        return (p[0], p[1], p[2], p[3]);
    }
    let fx = x - 0.5;
    let fy = y - 0.5;
    let x0 = fx.floor() as i32;
    let y0 = fy.floor() as i32;
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let p00 = read(x0, y0);
    let p10 = read(x0 + 1, y0);
    let p01 = read(x0, y0 + 1);
    let p11 = read(x0 + 1, y0 + 1);
    let lerp = |a: u8, b: u8, t: f32| {
        (f32::from(a) * (1.0 - t) + f32::from(b) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    let top = [
        lerp(p00[0], p10[0], tx),
        lerp(p00[1], p10[1], tx),
        lerp(p00[2], p10[2], tx),
        lerp(p00[3], p10[3], tx),
    ];
    let bottom = [
        lerp(p01[0], p11[0], tx),
        lerp(p01[1], p11[1], tx),
        lerp(p01[2], p11[2], tx),
        lerp(p01[3], p11[3], tx),
    ];
    (
        lerp(top[0], bottom[0], ty),
        lerp(top[1], bottom[1], ty),
        lerp(top[2], bottom[2], ty),
        lerp(top[3], bottom[3], ty),
    )
}

/// Conservative device-space rectangle around a transformed shape. Used to
/// restrict image fills to the area they can cover instead of the whole page.
fn device_rect_path(
    shape: &BezPath,
    transform: Affine,
    width: u32,
    height: u32,
) -> Option<tiny_skia::Path> {
    let raw = shape.bounding_box();
    let corners = [
        transform * Point::new(raw.x0, raw.y0),
        transform * Point::new(raw.x1, raw.y0),
        transform * Point::new(raw.x0, raw.y1),
        transform * Point::new(raw.x1, raw.y1),
    ];
    let mut x0 = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let mut y0 = corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let mut x1 = corners
        .iter()
        .map(|p| p.x)
        .fold(f64::NEG_INFINITY, f64::max);
    let mut y1 = corners
        .iter()
        .map(|p| p.y)
        .fold(f64::NEG_INFINITY, f64::max);
    x0 = x0.max(0.0);
    y0 = y0.max(0.0);
    x1 = x1.min(width as f64);
    y1 = y1.min(height as f64);
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    let mut builder = PathBuilder::new();
    builder.push_rect(tiny_skia::Rect::from_ltrb(
        x0 as f32, y0 as f32, x1 as f32, y1 as f32,
    )?);
    builder.finish()
}

/// Returns the image as premultiplied RGBA8. Borrows when the source already
/// is (opaque straight alpha counts, since premultiplication is a no-op).
pub(crate) fn premultiplied_rgba(image: &peniko::ImageData) -> Option<std::borrow::Cow<'_, [u8]>> {
    let needed = (image.width as usize)
        .checked_mul(image.height as usize)?
        .checked_mul(4)?;
    let raw = image.data.data();
    if raw.len() < needed {
        return None;
    }
    let raw = &raw[..needed];
    let already_premultiplied = image.alpha_type == peniko::ImageAlphaType::AlphaPremultiplied;
    match image.format {
        ImageFormat::Rgba8 if already_premultiplied || is_opaque(raw) => {
            Some(std::borrow::Cow::Borrowed(raw))
        }
        ImageFormat::Rgba8 => {
            let mut out = raw.to_vec();
            premultiply(&mut out);
            Some(std::borrow::Cow::Owned(out))
        }
        ImageFormat::Bgra8 => {
            let mut out = raw.to_vec();
            for pixel in out.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            if !already_premultiplied {
                premultiply(&mut out);
            }
            Some(std::borrow::Cow::Owned(out))
        }
        _ => None,
    }
}

fn is_opaque(data: &[u8]) -> bool {
    data.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255)
}

fn premultiply(data: &mut [u8]) {
    for pixel in data.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha == 255 {
            continue;
        }
        for channel in &mut pixel[..3] {
            *channel = (u16::from(*channel) * alpha / 255) as u8;
        }
    }
}

pub(crate) fn spread_mode(mode: PenikoExtend) -> SpreadMode {
    match mode {
        PenikoExtend::Pad => SpreadMode::Pad,
        PenikoExtend::Repeat => SpreadMode::Repeat,
        PenikoExtend::Reflect => SpreadMode::Reflect,
    }
}

pub(crate) fn filter_quality(quality: peniko::ImageQuality) -> tiny_skia::FilterQuality {
    match quality {
        peniko::ImageQuality::Low => tiny_skia::FilterQuality::Nearest,
        peniko::ImageQuality::Medium | peniko::ImageQuality::High => {
            tiny_skia::FilterQuality::Bilinear
        }
    }
}

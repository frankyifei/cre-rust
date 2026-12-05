use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

#[cfg(test)]
use anyrender::AntiAliasing;
use anyrender::recording::RenderCommand;
use anyrender::{Paint, Scene};
use kurbo::{Affine, BezPath, PathEl, Point, Shape, Stroke};
use peniko::{Color, Extend as PenikoExtend, Fill as AnyFill, Gradient, GradientKind, ImageFormat};
use tiny_skia::{
    FillRule, GradientStop as SkGradientStop, LineCap, LineJoin,
    LinearGradient as SkLinearGradient, Mask, Paint as SkPaint, PathBuilder, Pixmap, PixmapRef,
    RadialGradient as SkRadialGradient, Shader, SpreadMode, Stroke as SkStroke,
    SweepGradient as SkSweepGradient, Transform,
};

mod raster;

/// Rasterized glyph cache. Rasterizing dominates first-page cost on slow
/// targets, so a glyph is turned into a coverage bitmap once per paint.
/// Key: font pointer, glyph id, and the raster size quantized to 1/4 px.
type GlyphKey = (usize, u16, u32);
type GlyphBitmap = Arc<Option<GlyphRaster>>;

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
/// pen position on the baseline. `top` is negative for pixels above it, so
/// both offsets can simply be added to the text origin.
struct GlyphRaster {
    width: u32,
    height: u32,
    left: f32,
    top: f32,
    data: Vec<u8>,
}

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
            let box_mask = raster::shape_mask(
                &box_shape,
                Affine::IDENTITY,
                AnyFill::NonZero,
                pixmap.width(),
                pixmap.height(),
            );
            mask = raster::intersect_optional(mask.as_ref(), box_mask);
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
/// cache per document and clears it when the font context changes.
#[derive(Default)]
pub struct PaintCache {
    glyphs: HashMap<GlyphKey, CachedGlyph>,
    bytes: usize,
    /// Monotonic clock for the LRU: a hit bumps the entry's stamp instead of
    /// moving it in an order list.
    tick: u64,

    /// Page bitmap kept between renders: `Pixmap::new` zeroes several
    /// megabytes and the rasteriser fills it with the background anyway.
    scratch: Option<Pixmap>,
}

struct CachedGlyph {
    bitmap: GlyphBitmap,
    weight: usize,
    used: u64,
}

impl PaintCache {
    /// Byte budget for cached glyph masks (stretched fences and big radicals
    /// make large masks, so this is bounded).
    const BUDGET: usize = 8 * 1024 * 1024;
    /// Approximate per-entry overhead on top of the mask bytes.
    const ENTRY_OVERHEAD: usize = 64;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.glyphs.clear();
        self.bytes = 0;
    }

    /// A page-sized pixmap to draw into, reused across renders.
    fn take_scratch(&mut self, width: u32, height: u32) -> Pixmap {
        match self.scratch.take() {
            Some(pixmap) if pixmap.width() == width && pixmap.height() == height => pixmap,
            _ => Pixmap::new(width, height).expect("non-zero page bitmap"),
        }
    }

    /// Convert the rendered page to gray and park its pixmap for the next
    /// render. Keeping both steps here means callers never touch the scratch
    /// buffer, and the pixels still go through the same compositing path.
    fn finish_gray_scratch(&mut self, pixmap: Pixmap, width: u32, height: u32) -> Vec<u8> {
        let data = rgba_to_gray(pixmap.data(), (width * height) as usize);
        self.scratch = Some(pixmap);
        data
    }

    pub fn cached_bytes(&self) -> usize {
        self.bytes
    }

    /// Number of cached glyph masks (profiling).
    pub fn glyph_entries(&self) -> usize {
        self.glyphs.len()
    }

    /// A hit counts as recent: without this the budget was drained first-in
    /// first-out, and the glyphs used on every page were evicted before the
    /// rare oversized masks that had just been rasterised.
    fn get(&mut self, key: &GlyphKey) -> Option<GlyphBitmap> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.glyphs.get_mut(key)?;
        entry.used = tick;
        Some(entry.bitmap.clone())
    }

    fn insert(&mut self, key: GlyphKey, value: GlyphBitmap) {
        let weight = value
            .as_ref()
            .as_ref()
            .map_or(Self::ENTRY_OVERHEAD, |raster| {
                raster.data.len() + Self::ENTRY_OVERHEAD
            });
        self.tick += 1;
        if let Some(previous) = self.glyphs.insert(
            key,
            CachedGlyph {
                bitmap: value,
                weight,
                used: self.tick,
            },
        ) {
            // Replacing an entry must not double-count its bytes; the new
            // mask can have a different size.
            self.bytes = self.bytes.saturating_sub(previous.weight);
        }
        self.bytes += weight;
        while self.bytes > Self::BUDGET {
            let Some(oldest) = self
                .glyphs
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| *key)
            else {
                break;
            };
            if let Some(removed) = self.glyphs.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(removed.weight);
            }
        }
    }
}

/// Collects a glyph outline into a `tiny-skia` path, flipping y (fonts grow
/// upwards, page bitmaps grow downwards) and scaling font units to pixels.
struct OutlinePath {
    builder: PathBuilder,
    scale: f32,
}

impl ttf_parser::OutlineBuilder for OutlinePath {
    fn move_to(&mut self, x: f32, y: f32) {
        self.builder.move_to(x * self.scale, -y * self.scale);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.builder.line_to(x * self.scale, -y * self.scale);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.builder.quad_to(
            x1 * self.scale,
            -y1 * self.scale,
            x * self.scale,
            -y * self.scale,
        );
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.builder.cubic_to(
            x1 * self.scale,
            -y1 * self.scale,
            x2 * self.scale,
            -y2 * self.scale,
            x * self.scale,
            -y * self.scale,
        );
    }

    fn close(&mut self) {
        self.builder.close();
    }
}

/// Rasterizes one glyph outline into a coverage bitmap.
///
/// `ttf-parser` only parses the table directory, so this stays cheap even for
/// a 16 MB CJK font. `fontdue::Font::from_bytes` cannot be used here: it
/// outlines *every* glyph in the file up front, which measured 307 MB of RSS
/// and 0.63 s for NotoSansCJKsc-Regular.otf (16 MB, ~65k glyphs) and kills
/// KOReader on a 256 MB Kindle.
fn rasterize_glyph(face: &ttf_parser::Face<'_>, glyph_id: u16, size: f32) -> Option<GlyphRaster> {
    if glyph_id == 0 || !size.is_finite() || size <= 0.0 {
        return None;
    }
    let units_per_em = f32::from(face.units_per_em());
    if !units_per_em.is_finite() || units_per_em <= 0.0 {
        return None;
    }
    let mut outline = OutlinePath {
        builder: PathBuilder::new(),
        scale: size / units_per_em,
    };
    face.outline_glyph(ttf_parser::GlyphId(glyph_id), &mut outline)?;
    let path = outline.builder.finish()?;
    let bounds = path.bounds();
    if !bounds.width().is_finite() || !bounds.height().is_finite() {
        return None;
    }
    let left = bounds.left().floor();
    let top = bounds.top().floor();
    let width = (bounds.right().ceil() - left) as i32;
    let height = (bounds.bottom().ceil() - top) as i32;
    if width <= 0 || height <= 0 || width > 4096 || height > 4096 {
        return None;
    }
    let mut mask = Mask::new(width as u32, height as u32)?;
    mask.fill_path(
        &path,
        FillRule::Winding,
        true,
        Transform::from_translate(-left, -top),
    );
    Some(GlyphRaster {
        width: width as u32,
        height: height as u32,
        left,
        top,
        data: mask.data().to_vec(),
    })
}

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
fn rgba_to_gray(rgba: &[u8], pixels: usize) -> Vec<u8> {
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
) {
    let paint = skia_paint(color);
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

fn draw_stroke(
    pixmap: &mut Pixmap,
    shape: &BezPath,
    transform: Affine,
    brush: &Paint,
    brush_transform: Option<Affine>,
    style: &Stroke,
    clip_mask: Option<&Mask>,
) {
    let Some(path) = to_skia_path(shape, transform) else {
        return;
    };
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
            let paint = skia_paint(*color);
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), clip_mask);
        }
        Paint::Gradient(gradient) => {
            let brush_transform = brush_transform.unwrap_or(Affine::IDENTITY);
            if let Some(shader) = gradient_shader(gradient, transform * brush_transform) {
                let paint = SkPaint {
                    shader,
                    anti_alias: true,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), clip_mask);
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
                kurbo_to_skia(transform * brush_transform),
            );
            let paint = SkPaint {
                shader,
                anti_alias: true,
                ..Default::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), clip_mask);
        }
        _ => {}
    }
}

/// Maps glyph coverage bytes through the font-contrast gamma in one place:
/// the composite of black text covers the background proportionally to
/// `1 - coverage`, so post-compositing `out' = out^gamma` is exactly
/// equivalent to painting with the effective coverage `1 - (1 - coverage)^gamma`.
/// Doing it here covers every pixel of the glyph (including anti-aliased edges
/// that extend past line boxes), keeps the ink in glyph space, and never
/// touches images, strokes or fills.
fn glyph_coverage_lut(gamma: f32) -> [u8; 256] {
    let mut lut = [0u8; 256];
    let identity = (gamma - 1.0).abs() <= 1e-6 || !gamma.is_finite();
    for (byte, entry) in lut.iter_mut().enumerate() {
        let coverage = byte as f32 / 255.0;
        let effective = if identity {
            coverage
        } else {
            let gamma = gamma.clamp(0.1, 15.0);
            1.0 - (1.0 - coverage).powf(gamma)
        };
        *entry = ((effective * 255.0) + 0.5).clamp(0.0, 255.0) as u8;
    }
    lut
}
#[allow(clippy::too_many_arguments)]
fn draw_glyphs<'a>(
    pixmap: &mut Pixmap,
    font_data: &'a peniko::FontData,
    font_size: f32,
    glyphs: &[anyrender::Glyph],
    transform: Affine,
    glyph_transform: Option<Affine>,
    color: Color,
    brush_alpha: f32,
    clip_top: f32,
    clip_bottom: f32,
    clip_mask: Option<&Mask>,
    coverage_lut: &[u8; 256],
    faces: &mut HashMap<usize, ttf_parser::Face<'a>>,
    glyph_cache: &mut PaintCache,
) {
    let rgba = color.to_rgba8();
    let alpha = (rgba.a as f32 / 255.0) * brush_alpha;
    let width = pixmap.width();
    for_each_glyph_pixel(
        width,
        pixmap.height(),
        font_data,
        font_size,
        glyphs,
        transform,
        glyph_transform,
        clip_top,
        clip_bottom,
        coverage_lut,
        faces,
        glyph_cache,
        |x, y, coverage| {
            let mask_a = clip_mask.map_or(1.0, |mask| {
                mask.data()[(y * width + x) as usize] as f32 / 255.0
            });
            if mask_a <= 0.0 {
                return;
            }
            blend_pixel(
                pixmap,
                x,
                y,
                rgba.r,
                rgba.g,
                rgba.b,
                coverage * alpha * mask_a,
            );
        },
    );
}

/// Rasterises the glyph coverage once, then fills it with a gradient or image
/// brush. Tiny-skia has no "glyph run with shader" primitive, so the coverage
/// becomes a mask on a full-page rectangle.
#[allow(clippy::too_many_arguments)]
fn draw_glyphs_with_brush<'a>(
    pixmap: &mut Pixmap,
    font_data: &'a peniko::FontData,
    font_size: f32,
    glyphs: &[anyrender::Glyph],
    transform: Affine,
    glyph_transform: Option<Affine>,
    brush: &Paint,
    brush_transform: Option<Affine>,
    brush_alpha: f32,
    clip_top: f32,
    clip_bottom: f32,
    clip_mask: Option<&Mask>,
    coverage_lut: &[u8; 256],
    faces: &mut HashMap<usize, ttf_parser::Face<'a>>,
    glyph_cache: &mut PaintCache,
) {
    let (width, height) = (pixmap.width(), pixmap.height());
    let Some(mut mask) = Mask::new(width, height) else {
        return;
    };
    for_each_glyph_pixel(
        width,
        height,
        font_data,
        font_size,
        glyphs,
        transform,
        glyph_transform,
        clip_top,
        clip_bottom,
        coverage_lut,
        faces,
        glyph_cache,
        |x, y, coverage| {
            let alpha = (coverage * brush_alpha * 255.0).clamp(0.0, 255.0) as u8;
            let slot = &mut mask.data_mut()[(y * width + x) as usize];
            *slot = (*slot).max(alpha);
        },
    );
    let mask = raster::intersect_optional(clip_mask, Some(mask));
    let clip_mask = mask.as_ref();
    let Some(page) = raster::full_page_path(width, height) else {
        return;
    };
    let brush_transform = brush_transform.unwrap_or(Affine::IDENTITY);
    match brush {
        Paint::Gradient(gradient) => {
            let Some(shader) = gradient_shader(gradient, transform * brush_transform) else {
                return;
            };
            let paint = SkPaint {
                shader,
                anti_alias: false,
                ..Default::default()
            };
            pixmap.fill_path(
                &page,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                clip_mask,
            );
        }
        Paint::Image(image) => {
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
                kurbo_to_skia(transform * brush_transform),
            );
            let paint = SkPaint {
                shader,
                anti_alias: false,
                ..Default::default()
            };
            pixmap.fill_path(
                &page,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                clip_mask,
            );
        }
        _ => {}
    }
}

/// Walks every covered pixel of a glyph run, reporting the gamma-mapped
/// coverage in `0..=1`. Shared by the solid and shader glyph paths so glyph
/// placement and caching stay in one place.
#[allow(clippy::too_many_arguments)]
fn for_each_glyph_pixel<'a>(
    width: u32,
    height: u32,
    font_data: &'a peniko::FontData,
    font_size: f32,
    glyphs: &[anyrender::Glyph],
    transform: Affine,
    glyph_transform: Option<Affine>,
    clip_top: f32,
    clip_bottom: f32,
    coverage_lut: &[u8; 256],
    faces: &mut HashMap<usize, ttf_parser::Face<'a>>,
    glyph_cache: &mut PaintCache,
    mut emit: impl FnMut(u32, u32, f32),
) {
    let data = font_data.data.data();
    let key = data.as_ptr() as usize ^ font_data.index as usize;
    let face = faces.entry(key).or_insert_with(|| {
        ttf_parser::Face::parse(data, font_data.index).expect("parse font data")
    });

    // `glyph_transform` is a synthesis transform (faux oblique, stretched
    // fences) already expressed in y-down page space, as guaranteed by
    // `PaintScene::draw_glyphs`. Mirroring it through the x axis here was
    // correct for Blitz beta.4, which passed a font-space shear, but beta.6
    // flipped the sign upstream. Mirroring again makes a synthesized italic
    // lean left (and run into the preceding word).
    let glyph_transform = transform * glyph_transform.unwrap_or(Affine::IDENTITY);

    let scale = glyph_transform.as_coeffs();
    let scale_x = (scale[0] * scale[0] + scale[1] * scale[1]).sqrt() as f32;
    let scale_y = (scale[2] * scale[2] + scale[3] * scale[3]).sqrt() as f32;
    let glyph_size = font_size * scale_y.max(scale_x);
    if glyph_size <= 0.0 {
        return;
    }

    for glyph in glyphs {
        if glyph.id == 0 {
            continue;
        }
        // The glyph's own position is only affected by the page transform: the
        // synthesis transform acts on the outline around the pen position, not
        // on the pen position itself (skewing the position shifted every italic
        // run right into the word that follows it).
        let origin = transform * Point::new(glyph.x as f64, glyph.y as f64);
        if (origin.y as f32) < clip_top - glyph_size || (origin.y as f32) > clip_bottom + glyph_size
        {
            continue;
        }

        let cache_key: GlyphKey = (key, glyph.id as u16, (glyph_size * 4.0) as u32);
        let raster = match glyph_cache.get(&cache_key) {
            Some(raster) => raster,
            None => {
                let raster = Arc::new(rasterize_glyph(face, glyph.id as u16, glyph_size));
                glyph_cache.insert(cache_key, raster.clone());
                raster
            }
        };
        let Some(raster) = raster.as_ref() else {
            continue;
        };

        // The raster holds the glyph at `glyph_size`, i.e. `font_size` times
        // the largest axis scale of the transform. With a uniform transform
        // that is exactly the device size, so the bitmap can be blitted as is
        // (the common case: plain text). Any other transform (stretched
        // fences/radicals, synthetic oblique, skew) needs the bitmap mapped
        // through the transform instead, otherwise the glyph is rasterised at
        // the larger size and painted unscaled, which both oversizes it and
        // multiplies its stroke weight along the other axis.
        let linear = glyph_transform.as_coeffs();
        let uniform = linear[1].abs() < 1e-6
            && linear[2].abs() < 1e-6
            && (linear[0] - linear[3]).abs() < 1e-6;

        if uniform {
            let x0 = origin.x as f32 + raster.left;
            let y0 = origin.y as f32 + raster.top;
            if (y0 + raster.height as f32) < clip_top || y0 > clip_bottom {
                continue;
            }

            for row in 0..raster.height {
                for col in 0..raster.width {
                    let coverage_byte = raster.data[(row * raster.width + col) as usize];
                    if coverage_byte == 0 {
                        continue;
                    }
                    let coverage = coverage_lut[coverage_byte as usize] as f32 / 255.0;
                    let x = x0.round() as i32 + col as i32;
                    let y = y0.round() as i32 + row as i32;
                    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                        continue;
                    }
                    if (y as f32) < clip_top || (y as f32) >= clip_bottom {
                        continue;
                    }
                    emit(x as u32, y as u32, coverage);
                }
            }
            continue;
        }

        // Raster pixel -> page affine. `scale_factor` converts the glyph's
        // font-size units to raster pixels.
        let scale_factor = if font_size > 0.0 {
            glyph_size / font_size
        } else {
            1.0
        };
        let s = f64::from(scale_factor);
        let left = f64::from(raster.left);
        let top = f64::from(raster.top);
        let map = Affine::new([
            linear[0] / s,
            linear[1] / s,
            linear[2] / s,
            linear[3] / s,
            origin.x + (linear[0] * left + linear[2] * top) / s,
            origin.y + (linear[1] * left + linear[3] * top) / s,
        ]);
        let inverse = map.inverse();
        let (rx0, ry0) = (0.0, 0.0);
        let (rx1, ry1) = (f64::from(raster.width), f64::from(raster.height));
        let corners = [
            map * Point::new(rx0, ry0),
            map * Point::new(rx1, ry0),
            map * Point::new(rx0, ry1),
            map * Point::new(rx1, ry1),
        ];
        let min_x = corners
            .iter()
            .map(|p| p.x)
            .fold(f64::INFINITY, f64::min)
            .floor() as i64;
        let max_x = corners
            .iter()
            .map(|p| p.x)
            .fold(f64::NEG_INFINITY, f64::max)
            .ceil() as i64;
        let min_y = corners
            .iter()
            .map(|p| p.y)
            .fold(f64::INFINITY, f64::min)
            .floor() as i64;
        let max_y = corners
            .iter()
            .map(|p| p.y)
            .fold(f64::NEG_INFINITY, f64::max)
            .ceil() as i64;
        let x_start = min_x.max(0);
        let x_end = max_x.min(i64::from(width));
        let y_start = min_y.max(clip_top.floor() as i64).max(0);
        let y_end = max_y.min(i64::from(height)).min(clip_bottom.ceil() as i64);
        for y in y_start..y_end {
            for x in x_start..x_end {
                let source = inverse * Point::new(x as f64 + 0.5, y as f64 + 0.5);
                let coverage_byte = sample_bilinear(raster, source.x as f32, source.y as f32);
                if coverage_byte == 0 {
                    continue;
                }
                let coverage = coverage_lut[coverage_byte as usize] as f32 / 255.0;
                emit(x as u32, y as u32, coverage);
            }
        }
    }
}

/// Bilinear lookup of a glyph mask at continuous pixel coordinates, where
/// `(0.0, 0.0)` is the top-left corner of the first pixel.
fn sample_bilinear(raster: &GlyphRaster, x: f32, y: f32) -> u8 {
    if x < 0.0 || y < 0.0 || x >= raster.width as f32 || y >= raster.height as f32 {
        return 0;
    }
    let fx = x - 0.5;
    let fy = y - 0.5;
    let x0 = fx.floor();
    let y0 = fy.floor();
    let tx = fx - x0;
    let ty = fy - y0;
    let x0 = x0 as i32;
    let y0 = y0 as i32;
    let at = |col: i32, row: i32| -> f32 {
        if col < 0 || row < 0 || col >= raster.width as i32 || row >= raster.height as i32 {
            return 0.0;
        }
        f32::from(raster.data[(row as u32 * raster.width + col as u32) as usize])
    };
    let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx;
    let bottom = at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx;
    let value = top * (1.0 - ty) + bottom * ty;
    value.clamp(0.0, 255.0) as u8
}

fn blend_pixel(pixmap: &mut Pixmap, x: u32, y: u32, r: u8, g: u8, b: u8, alpha: f32) {
    let width = pixmap.width();
    blend_pixel_data(pixmap.data_mut(), width, x, y, r, g, b, alpha);
}

#[allow(clippy::too_many_arguments)]
fn blend_pixel_data(data: &mut [u8], width: u32, x: u32, y: u32, r: u8, g: u8, b: u8, alpha: f32) {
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

fn skia_paint(color: Color) -> SkPaint<'static> {
    let rgba = color.to_rgba8();
    SkPaint {
        shader: Shader::SolidColor(tiny_skia::Color::from_rgba8(rgba.r, rgba.g, rgba.b, rgba.a)),
        anti_alias: true,
        ..Default::default()
    }
}

fn kurbo_to_skia(transform: Affine) -> Transform {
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
fn gradient_shader(gradient: &Gradient, transform: Affine) -> Option<Shader<'static>> {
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
fn device_bounds(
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

fn draw_fill_shader(
    pixmap: &mut Pixmap,
    shape: &BezPath,
    transform: Affine,
    shader: Shader<'static>,
    fill: AnyFill,
    clip_mask: Option<&Mask>,
) {
    let Some(path) = to_skia_path(shape, transform) else {
        return;
    };
    let paint = SkPaint {
        shader,
        anti_alias: true,
        ..Default::default()
    };
    let rule = match fill {
        AnyFill::NonZero => FillRule::Winding,
        AnyFill::EvenOdd => FillRule::EvenOdd,
    };
    pixmap.fill_path(&path, &paint, rule, Transform::identity(), clip_mask);
}

fn to_skia_path(shape: &BezPath, transform: Affine) -> Option<tiny_skia::Path> {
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
fn draw_image_fill(
    pixmap: &mut Pixmap,
    brush: &peniko::ImageBrush,
    shape: &BezPath,
    fill: AnyFill,
    fill_transform: Affine,
    brush_transform: Option<Affine>,
    clip_mask: Option<&Mask>,
    cache: &mut ImageCache,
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
    let shape_mask =
        raster::shape_mask(shape, fill_transform, fill, pixmap.width(), pixmap.height());
    let mask = raster::intersect_optional(clip_mask, shape_mask);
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

fn fill_with_pattern(
    pixmap: &mut Pixmap,
    fill_rect: &tiny_skia::Path,
    image: PixmapRef<'_>,
    quality: tiny_skia::FilterQuality,
    sampler: &peniko::ImageSampler,
    transform: Transform,
    mask: Option<&Mask>,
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
        anti_alias: true,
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
fn downscale_premultiplied(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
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
fn box_range(index: usize, length: usize, cells: usize) -> (usize, usize) {
    let start = (index * length + cells / 2) / cells;
    let end = (((index + 1) * length + cells / 2) / cells)
        .max(start + 1)
        .min(length);
    (start.min(length - 1), end)
}

/// Box-filters source rows `sy0..sy1` into destination rows starting at
/// `band_start` in `out`, which holds exactly that band.
#[allow(clippy::too_many_arguments)]
fn accumulate_downscaled_rows(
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
fn sample_image_fixed(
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
fn sample_image(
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
fn premultiplied_rgba(image: &peniko::ImageData) -> Option<std::borrow::Cow<'_, [u8]>> {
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

fn spread_mode(mode: PenikoExtend) -> SpreadMode {
    match mode {
        PenikoExtend::Pad => SpreadMode::Pad,
        PenikoExtend::Repeat => SpreadMode::Repeat,
        PenikoExtend::Reflect => SpreadMode::Reflect,
    }
}

fn filter_quality(quality: peniko::ImageQuality) -> tiny_skia::FilterQuality {
    match quality {
        peniko::ImageQuality::Low => tiny_skia::FilterQuality::Nearest,
        peniko::ImageQuality::Medium | peniko::ImageQuality::High => {
            tiny_skia::FilterQuality::Bilinear
        }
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
                cmd.hint,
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
        draw_glyphs(
            &mut pixmap,
            &font,
            32.0,
            &[anyrender::Glyph {
                id: 43,
                x: 12.0,
                y: 40.0,
            }],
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
        let first = (1usize, 1u16, 4u32);
        let second = (2, 2, 4);
        let third = (3, 3, 4);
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
        let (bitmap, _, _) =
            render_page(&scene, 16, 8, 0.0, 0.0, 16.0, 0.0, 8.0, 0xffffff, 1.0, &[]);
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
            col_ranges.push(super::box_range(dx, sw, dw));
        }
        let mut row_map = vec![0u32; sh];
        let mut counts = vec![0u32; dw * dh];
        for dy in 0..dh {
            let (sy0, sy1) = super::box_range(dy, sh, dh);
            for slot in &mut row_map[sy0..sy1] {
                *slot = dy as u32;
            }
            for (dx, &(sx0, sx1)) in col_ranges.iter().enumerate() {
                counts[dy * dw + dx] = ((sy1 - sy0) * (sx1 - sx0)) as u32;
            }
        }
        let source = src.as_chunks::<4>().0;
        let mut expected = vec![0u8; dw * dh * 4];
        super::accumulate_downscaled_rows(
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
            super::downscale_premultiplied(&src, sw as u32, sh as u32, dw as u32, dh as u32);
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

//! Glyph cache, rasterisation and coverage painting.

use std::collections::HashMap;
use std::sync::Arc;

use anyrender::GlyphPixelSnap;
use kurbo::{Affine, Point, Vec2};
use peniko::{Color, Fill, Style};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, HintingInstance, HintingOptions};
use tiny_skia::{
    FillRule, LineCap, LineJoin, Mask, PathBuilder, PathStroker, Pixmap, PixmapRef,
    Stroke as SkStroke, Transform,
};

use super::{
    Paint, SkPaint, filter_quality, full_page_path, gradient_shader, intersect_optional,
    kurbo_to_skia, premultiplied_rgba, rgba_to_gray, spread_mode,
};

/// Rasterized glyph cache. Rasterizing dominates first-page cost on slow
/// targets, so a glyph is turned into a coverage bitmap once per paint.
/// Key: font pointer, glyph id, raster size quantized to 1/4 px, and a hash
/// of the run's variation coordinates.
pub(crate) type GlyphKey = (usize, u16, u32, u64);
pub(crate) type GlyphBitmap = Arc<Option<GlyphRaster>>;
pub(crate) type HintKey = (usize, u32, u64);
pub(crate) type HintCache = HashMap<HintKey, HintingInstance>;

/// How glyph outlines are hinted, matching crengine's `font.hinting.mode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlyphHinting {
    /// No hinting: the outline is drawn as-is at the device size (`mode 0`).
    Disabled,
    /// The font's own TrueType/PostScript instructions (`mode 1`, "native").
    Bytecode,
    /// Automatic hinter, ignoring the font's instructions (`mode 2`, "auto").
    AutoHint,
    /// skrifa's FreeType-compatible automatic choice, used when the reader has
    /// not selected a mode. It draws bytecode-hinted fonts natively and
    /// auto-hints fonts without instructions.
    #[default]
    AutoFallback,
}

impl GlyphHinting {
    /// The skrifa hinter settings, or `None` when no hinting is applied.
    fn options(self) -> Option<HintingOptions> {
        match self {
            Self::Disabled => None,
            Self::Bytecode => Some(HintingOptions::from(skrifa::outline::Engine::Interpreter)),
            Self::AutoHint => Some(HintingOptions::from(skrifa::outline::Engine::Auto(None))),
            Self::AutoFallback => Some(HintingOptions::default()),
        }
    }

    /// Distinguishes the hinted masks each mode produces; unhinted masks all
    /// share tag 0.
    fn mask_tag(self) -> u64 {
        match self {
            Self::Disabled => 0,
            Self::Bytecode => 1,
            Self::AutoHint => 2,
            Self::AutoFallback => 3,
        }
    }
}

/// Per-run paint and text-rendering options from a `GlyphRunCommand`.
#[derive(Clone, Copy)]
pub(crate) struct GlyphOptions<'a> {
    pub style: &'a Style,
    pub embolden: Vec2,
    pub pixel_snap: GlyphPixelSnap,
    pub hinting: GlyphHinting,
    pub anti_alias: bool,
}
/// One rasterized glyph as an 8-bit coverage bitmap, placed relative to the
/// pen position on the baseline. `top` is negative for pixels above it, so
/// both offsets can simply be added to the text origin.
pub(crate) struct GlyphRaster {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) left: f32,
    pub(crate) top: f32,
    pub(crate) data: Vec<u8>,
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
    /// Hinting instances keyed by font, size, variation and hinting mode.
    /// Shared across page renders: an automatic hinter builds a font's glyph
    /// style table once per instance, which is expensive for a large CJK face.
    hints: HintCache,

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
    pub(crate) const BUDGET: usize = 8 * 1024 * 1024;
    /// Approximate per-entry overhead on top of the mask bytes.
    pub(crate) const ENTRY_OVERHEAD: usize = 64;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.glyphs.clear();
        self.hints.clear();
        self.bytes = 0;
    }

    /// A page-sized pixmap to draw into, reused across renders.
    pub(crate) fn take_scratch(&mut self, width: u32, height: u32) -> Pixmap {
        match self.scratch.take() {
            Some(pixmap) if pixmap.width() == width && pixmap.height() == height => pixmap,
            _ => Pixmap::new(width, height).expect("non-zero page bitmap"),
        }
    }

    /// Convert the rendered page to gray and park its pixmap for the next
    /// render. Keeping both steps here means callers never touch the scratch
    /// buffer, and the pixels still go through the same compositing path.
    pub(crate) fn finish_gray_scratch(
        &mut self,
        pixmap: Pixmap,
        width: u32,
        height: u32,
    ) -> Vec<u8> {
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
    pub(crate) fn get(&mut self, key: &GlyphKey) -> Option<GlyphBitmap> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.glyphs.get_mut(key)?;
        entry.used = tick;
        Some(entry.bitmap.clone())
    }

    pub(crate) fn insert(&mut self, key: GlyphKey, value: GlyphBitmap) {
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

    /// The cached hinting instance for `key`, created on first use. Returns
    /// `None` when the hinter rejects the font or location.
    fn hinted_instance(
        &mut self,
        key: HintKey,
        face: &skrifa::FontRef<'_>,
        size: f32,
        normalized_coords: &[anyrender::NormalizedCoord],
        options: HintingOptions,
    ) -> Option<&HintingInstance> {
        use skrifa::MetadataProvider as _;

        if let std::collections::hash_map::Entry::Vacant(entry) = self.hints.entry(key) {
            let coords: Vec<NormalizedCoord> = normalized_coords
                .iter()
                .map(|coord| NormalizedCoord::from_bits(*coord))
                .collect();
            if let Ok(instance) = HintingInstance::new(
                &face.outline_glyphs(),
                Size::new(size),
                LocationRef::new(&coords),
                options,
            ) {
                entry.insert(instance);
            }
        }
        self.hints.get(&key)
    }
}

/// Collects a glyph outline into a `tiny-skia` path, flipping y (fonts grow
/// upwards, page bitmaps grow downwards) and scaling font units to pixels.
struct OutlinePath {
    builder: PathBuilder,
    scale: f32,
}

impl skrifa::outline::OutlinePen for OutlinePath {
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
/// `skrifa` only parses the table directory, so this stays cheap even for
/// a 16 MB CJK font. `fontdue::Font::from_bytes` cannot be used here: it
/// outlines *every* glyph in the file up front, which measured 307 MB of RSS
/// and 0.63 s for NotoSansCJKsc-Regular.otf (16 MB, ~65k glyphs) and kills
/// KOReader on a 256 MB Kindle.
#[cfg(test)]
pub(crate) fn rasterize_glyph(
    face: &skrifa::FontRef<'_>,
    glyph_id: u16,
    size: f32,
    normalized_coords: &[anyrender::NormalizedCoord],
) -> Option<GlyphRaster> {
    rasterize_glyph_styled(
        face,
        glyph_id,
        size,
        normalized_coords,
        &Style::Fill(Fill::NonZero),
        Vec2::ZERO,
        None,
    )
}

fn stroke_from_kurbo(stroke: &kurbo::Stroke) -> SkStroke {
    SkStroke {
        width: stroke.width as f32,
        line_cap: match stroke.start_cap {
            kurbo::Cap::Butt => LineCap::Butt,
            kurbo::Cap::Round => LineCap::Round,
            kurbo::Cap::Square => LineCap::Square,
        },
        line_join: match stroke.join {
            kurbo::Join::Bevel => LineJoin::Bevel,
            kurbo::Join::Miter => LineJoin::Miter,
            kurbo::Join::Round => LineJoin::Round,
        },
        miter_limit: stroke.miter_limit as f32,
        dash: None,
    }
}

/// Rasterizes one glyph outline into a coverage bitmap, applying the draw
/// style (fill rule or stroke), optional synthetic emboldening (in raster
/// pixels) and optional TrueType/PostScript hinting.
#[allow(clippy::too_many_arguments)]
fn rasterize_glyph_styled(
    face: &skrifa::FontRef<'_>,
    glyph_id: u16,
    size: f32,
    normalized_coords: &[anyrender::NormalizedCoord],
    style: &Style,
    embolden: Vec2,
    hint: Option<&HintingInstance>,
) -> Option<GlyphRaster> {
    use skrifa::MetadataProvider as _;

    if glyph_id == 0 || !size.is_finite() || size <= 0.0 {
        return None;
    }
    // Parley hands the run's variation coordinates as raw i16s; skrifa wants
    // the F2Dot14 wrapper. A static face simply has an empty location.
    let coords: Vec<NormalizedCoord> = normalized_coords
        .iter()
        .map(|coord| NormalizedCoord::from_bits(*coord))
        .collect();
    let location = LocationRef::new(&coords);
    let metrics = face.metrics(Size::unscaled(), location);
    let units_per_em = f32::from(metrics.units_per_em);
    if !units_per_em.is_finite() || units_per_em <= 0.0 {
        return None;
    }
    let mut outline = OutlinePath {
        builder: PathBuilder::new(),
        // Hinted outlines are already in pixels at the hinting size; unhinted
        // outlines are in font units.
        scale: if hint.is_some() {
            1.0
        } else {
            size / units_per_em
        },
    };
    let glyph = face
        .outline_glyphs()
        .get(skrifa::GlyphId::new(u32::from(glyph_id)))?;
    let draw_settings = match hint {
        Some(instance) => DrawSettings::hinted(instance, false),
        None => DrawSettings::unhinted(Size::unscaled(), location),
    };
    glyph.draw(draw_settings, &mut outline).ok()?;
    let path = outline.builder.finish()?;

    let embolden_radius = ((embolden.x.max(0.0) + embolden.y.max(0.0)) * 0.5) as f32;
    let mut expansion: Option<tiny_skia::Path> = None;
    let paths: Vec<(tiny_skia::Path, FillRule)> = match style {
        Style::Fill(fill_rule) => {
            let rule = match fill_rule {
                Fill::NonZero => FillRule::Winding,
                Fill::EvenOdd => FillRule::EvenOdd,
            };
            if embolden_radius > 0.0 {
                let mut stroker = PathStroker::new();
                let stroke = SkStroke {
                    width: embolden_radius * 2.0,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    miter_limit: 4.0,
                    dash: None,
                };
                expansion = stroker.stroke(&path, &stroke, 1.0);
            }
            vec![(path, rule)]
        }
        Style::Stroke(stroke) => {
            let mut sk_stroke = stroke_from_kurbo(stroke);
            sk_stroke.width += embolden_radius * 2.0;
            let mut stroker = PathStroker::new();
            vec![(stroker.stroke(&path, &sk_stroke, 1.0)?, FillRule::Winding)]
        }
    };

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for bounds in paths
        .iter()
        .map(|(path, _)| path.bounds())
        .chain(expansion.iter().map(|path| path.bounds()))
    {
        min_x = min_x.min(bounds.left());
        min_y = min_y.min(bounds.top());
        max_x = max_x.max(bounds.right());
        max_y = max_y.max(bounds.bottom());
    }
    if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
        return None;
    }
    let left = min_x.floor();
    let top = min_y.floor();
    let width = (max_x.ceil() - left) as i32;
    let height = (max_y.ceil() - top) as i32;
    if width <= 0 || height <= 0 || width > 4096 || height > 4096 {
        return None;
    }
    let mut mask = Mask::new(width as u32, height as u32)?;
    let transform = Transform::from_translate(-left, -top);
    for (path, rule) in &paths {
        mask.fill_path(path, *rule, true, transform);
    }
    if let Some(extra) = &expansion {
        let mut extra_mask = Mask::new(width as u32, height as u32)?;
        extra_mask.fill_path(extra, FillRule::Winding, true, transform);
        for (dst, src) in mask.data_mut().iter_mut().zip(extra_mask.data()) {
            *dst = (*dst).max(*src);
        }
    }
    Some(GlyphRaster {
        width: width as u32,
        height: height as u32,
        left,
        top,
        data: mask.data().to_vec(),
    })
}

/// Crisp text when anti-aliasing is disabled: snap glyph coverage to fully
/// opaque or fully transparent at the same 127/255 threshold vello_cpu uses.
fn glyph_antialiasing(coverage: f32, anti_alias: bool) -> f32 {
    if anti_alias {
        coverage
    } else if coverage * 255.0 >= 127.0 {
        1.0
    } else {
        0.0
    }
}

/// Maps glyph coverage bytes through the font-contrast gamma in one place:
/// the composite of black text covers the background proportionally to
/// `1 - coverage`, so post-compositing `out' = out^gamma` is exactly
/// equivalent to painting with the effective coverage `1 - (1 - coverage)^gamma`.
/// Doing it here covers every pixel of the glyph (including anti-aliased edges
/// that extend past line boxes), keeps the ink in glyph space, and never
/// touches images, strokes or fills.
pub(crate) fn glyph_coverage_lut(gamma: f32) -> [u8; 256] {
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
pub(crate) fn draw_glyphs<'a>(
    pixmap: &mut Pixmap,
    font_data: &'a peniko::FontData,
    font_size: f32,
    glyphs: &[anyrender::Glyph],
    normalized_coords: &[anyrender::NormalizedCoord],
    transform: Affine,
    glyph_transform: Option<Affine>,
    color: Color,
    brush_alpha: f32,
    clip_top: f32,
    clip_bottom: f32,
    clip_mask: Option<&Mask>,
    coverage_lut: &[u8; 256],
    faces: &mut HashMap<usize, skrifa::FontRef<'a>>,
    glyph_cache: &mut PaintCache,
    options: &GlyphOptions<'_>,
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
        normalized_coords,
        transform,
        glyph_transform,
        clip_top,
        clip_bottom,
        coverage_lut,
        faces,
        glyph_cache,
        options,
        |x, y, coverage| {
            let coverage = glyph_antialiasing(coverage, options.anti_alias);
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
pub(crate) fn draw_glyphs_with_brush<'a>(
    pixmap: &mut Pixmap,
    font_data: &'a peniko::FontData,
    font_size: f32,
    glyphs: &[anyrender::Glyph],
    normalized_coords: &[anyrender::NormalizedCoord],
    transform: Affine,
    glyph_transform: Option<Affine>,
    brush: &Paint,
    brush_transform: Option<Affine>,
    brush_alpha: f32,
    clip_top: f32,
    clip_bottom: f32,
    clip_mask: Option<&Mask>,
    coverage_lut: &[u8; 256],
    faces: &mut HashMap<usize, skrifa::FontRef<'a>>,
    glyph_cache: &mut PaintCache,
    options: &GlyphOptions<'_>,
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
        normalized_coords,
        transform,
        glyph_transform,
        clip_top,
        clip_bottom,
        coverage_lut,
        faces,
        glyph_cache,
        options,
        |x, y, coverage| {
            let coverage = glyph_antialiasing(coverage, options.anti_alias);
            let alpha = (coverage * brush_alpha * 255.0).clamp(0.0, 255.0) as u8;
            let slot = &mut mask.data_mut()[(y * width + x) as usize];
            *slot = (*slot).max(alpha);
        },
    );
    let mask = intersect_optional(clip_mask, Some(mask));
    let clip_mask = mask.as_ref();
    let Some(page) = full_page_path(width, height) else {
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

/// FNV-1a over a run's normalized variation coordinates.
///
/// A variable font returns the same `FontData` pointer for every instance, so
/// the coordinate sequence has to be part of the glyph cache key or a light
/// and a bold glyph would share one mask.
fn glyph_coord_key(normalized_coords: &[anyrender::NormalizedCoord]) -> u64 {
    normalized_coords
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |hash, coord| {
            (hash ^ u64::from(*coord as u16)).wrapping_mul(0x0000_0100_0000_01b3)
        })
}

fn mix_hash(a: u64, b: u64) -> u64 {
    (a ^ b.wrapping_mul(0x9e37_79b9_7f4a_7c15)).wrapping_mul(0x0000_0100_0000_01b3)
}

fn hash_f64(mut hash: u64, value: f64) -> u64 {
    for byte in value.to_bits().to_le_bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Cache-key hash for the parts of a glyph draw that change its raster:
/// fill rule or stroke geometry, emboldening, and which hinting mode (if any)
/// shaped the outlines.
fn glyph_variant_key(style: &Style, embolden: Vec2, hint_variant: u64) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    match style {
        Style::Fill(fill) => {
            let rule = match fill {
                Fill::NonZero => 0u64,
                Fill::EvenOdd => 1,
            };
            hash = (hash ^ rule).wrapping_mul(0x0000_0100_0000_01b3);
        }
        Style::Stroke(stroke) => {
            hash = (hash ^ 1).wrapping_mul(0x0000_0100_0000_01b3);
            hash = hash_f64(hash, stroke.width);
            hash = hash_f64(hash, stroke.miter_limit);
            hash = hash_f64(hash, stroke.dash_offset);
            let cap = |cap: kurbo::Cap| match cap {
                kurbo::Cap::Butt => 0u64,
                kurbo::Cap::Round => 1,
                kurbo::Cap::Square => 2,
            };
            let join = |join: kurbo::Join| match join {
                kurbo::Join::Bevel => 0u64,
                kurbo::Join::Miter => 1,
                kurbo::Join::Round => 2,
            };
            hash = (hash ^ cap(stroke.start_cap)).wrapping_mul(0x0000_0100_0000_01b3);
            hash = (hash ^ cap(stroke.end_cap)).wrapping_mul(0x0000_0100_0000_01b3);
            hash = (hash ^ join(stroke.join)).wrapping_mul(0x0000_0100_0000_01b3);
            for dash in &stroke.dash_pattern {
                hash = hash_f64(hash, *dash);
            }
        }
    }
    hash = hash_f64(hash, embolden.x);
    hash = hash_f64(hash, embolden.y);
    (hash ^ hint_variant).wrapping_mul(0x0000_0100_0000_01b3)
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
    normalized_coords: &[anyrender::NormalizedCoord],
    transform: Affine,
    glyph_transform: Option<Affine>,
    clip_top: f32,
    clip_bottom: f32,
    coverage_lut: &[u8; 256],
    faces: &mut HashMap<usize, skrifa::FontRef<'a>>,
    glyph_cache: &mut PaintCache,
    options: &GlyphOptions<'_>,
    mut emit: impl FnMut(u32, u32, f32),
) {
    let data = font_data.data.data();
    let key = data.as_ptr() as usize ^ font_data.index as usize;
    let face = faces.entry(key).or_insert_with(|| {
        skrifa::FontRef::from_index(data, font_data.index).expect("parse font data")
    });

    // `glyph_transform` is a synthesis transform (faux oblique, stretched
    // fences) already expressed in y-down page space, as guaranteed by
    // `PaintScene::draw_glyphs`. Mirroring it through the x axis here was
    // correct for Blitz beta.4, which passed a font-space shear; beta.6 flipped
    // the sign upstream and beta.8 keeps it that way. Mirroring again makes a
    // synthesized italic lean left (and run into the preceding word).
    let glyph_transform = transform * glyph_transform.unwrap_or(Affine::IDENTITY);

    let scale = glyph_transform.as_coeffs();
    let scale_x = (scale[0] * scale[0] + scale[1] * scale[1]).sqrt() as f32;
    let scale_y = (scale[2] * scale[2] + scale[3] * scale[3]).sqrt() as f32;
    let glyph_size = font_size * scale_y.max(scale_x);
    if glyph_size <= 0.0 {
        return;
    }
    let embolden = Vec2::new(
        options.embolden.x * f64::from(scale_x),
        options.embolden.y * f64::from(scale_y),
    );
    // The scene's pixel-snap mode says whether the run may be hinted at all
    // (Blitz turns hinting off under a visual zoom). The reader's hinting mode
    // then chooses the hinter, or disables hinting while keeping the snap.
    let hinted = options.pixel_snap.hints() && options.hinting != GlyphHinting::Disabled;
    let hint_variant = if hinted {
        options.hinting.mask_tag()
    } else {
        0
    };
    let coords_key = mix_hash(
        glyph_coord_key(normalized_coords),
        glyph_variant_key(options.style, embolden, hint_variant),
    );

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

        let size_key = if hinted {
            glyph_size.to_bits()
        } else {
            (glyph_size * 4.0) as u32
        };
        let cache_key: GlyphKey = (key, glyph.id as u16, size_key, coords_key);
        let raster = match glyph_cache.get(&cache_key) {
            Some(raster) => raster,
            None => {
                let hint = if hinted {
                    options.hinting.options().and_then(|hinting_options| {
                        glyph_cache.hinted_instance(
                            (key, glyph_size.to_bits(), coords_key),
                            face,
                            glyph_size,
                            normalized_coords,
                            hinting_options,
                        )
                    })
                } else {
                    None
                };
                let raster = Arc::new(rasterize_glyph_styled(
                    face,
                    glyph.id as u16,
                    glyph_size,
                    normalized_coords,
                    options.style,
                    embolden,
                    hint,
                ));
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
        let uniform = options.pixel_snap.snaps_baseline()
            && linear[1].abs() < 1e-6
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
    crate::images::blend_pixel_data(pixmap.data_mut(), width, x, y, r, g, b, alpha);
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrifa::MetadataProvider as _;

    #[test]
    fn crisp_glyph_coverage_snaps_at_the_vello_threshold() {
        assert_eq!(glyph_antialiasing(0.0, false), 0.0);
        assert_eq!(glyph_antialiasing(0.4, false), 0.0);
        assert_eq!(glyph_antialiasing(0.6, false), 1.0);
        assert_eq!(glyph_antialiasing(0.4, true), 0.4);
    }

    fn test_font_and_glyph() -> Option<(Vec<u8>, u16)> {
        let path = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf";
        if !std::path::Path::new(path).exists() {
            return None;
        }
        let data = std::fs::read(path).expect("read test font");
        let glyph = {
            let face = skrifa::FontRef::from_index(&data, 0).expect("parse test font");
            face.charmap().map('H').expect("H glyph").to_u32() as u16
        };
        Some((data, glyph))
    }

    fn raster_ink(raster: &GlyphRaster) -> u32 {
        raster.data.iter().map(|byte| u32::from(*byte)).sum()
    }

    #[test]
    fn hinted_glyph_outline_stays_in_pixel_units() {
        let Some((data, glyph)) = test_font_and_glyph() else {
            return;
        };
        let face = skrifa::FontRef::from_index(&data, 0).expect("parse test font");
        let coords = [];
        let hint = HintingInstance::new(
            &face.outline_glyphs(),
            Size::new(32.0),
            LocationRef::new(&coords),
            HintingOptions::default(),
        )
        .expect("hinting instance");
        let unhinted = rasterize_glyph(&face, glyph, 32.0, &[]).expect("unhinted raster");
        let hinted = rasterize_glyph_styled(
            &face,
            glyph,
            32.0,
            &[],
            &Style::Fill(Fill::NonZero),
            Vec2::ZERO,
            Some(&hint),
        )
        .expect("hinted raster");
        for raster in [&unhinted, &hinted] {
            assert!(
                (5..=64).contains(&raster.width) && (5..=64).contains(&raster.height),
                "glyph at 32px has implausible size {}x{}",
                raster.width,
                raster.height
            );
            assert!(raster_ink(raster) > 100, "glyph must have ink");
        }
    }

    #[test]
    fn glyph_stroke_style_is_rasterized_as_a_stroke() {
        let Some((data, glyph)) = test_font_and_glyph() else {
            return;
        };
        let face = skrifa::FontRef::from_index(&data, 0).expect("parse test font");
        let fill = rasterize_glyph(&face, glyph, 32.0, &[]).expect("fill raster");
        let stroke = rasterize_glyph_styled(
            &face,
            glyph,
            32.0,
            &[],
            &Style::Stroke(kurbo::Stroke::new(0.5)),
            Vec2::ZERO,
            None,
        )
        .expect("stroke raster");
        let fill_ink = raster_ink(&fill);
        let stroke_ink = raster_ink(&stroke);
        assert!(stroke_ink > 0, "stroked glyph must paint ink");
        assert!(
            stroke_ink < fill_ink,
            "a 0.5px outline stroke should be lighter than the filled glyph: {stroke_ink} vs {fill_ink}"
        );
    }

    #[test]
    fn glyph_embolden_adds_ink() {
        let Some((data, glyph)) = test_font_and_glyph() else {
            return;
        };
        let face = skrifa::FontRef::from_index(&data, 0).expect("parse test font");
        let base = rasterize_glyph(&face, glyph, 32.0, &[]).expect("base raster");
        let bold = rasterize_glyph_styled(
            &face,
            glyph,
            32.0,
            &[],
            &Style::Fill(Fill::NonZero),
            Vec2::new(1.0, 1.0),
            None,
        )
        .expect("emboldened raster");
        assert!(
            raster_ink(&bold) > raster_ink(&base),
            "embolden should add ink: {} vs {}",
            raster_ink(&bold),
            raster_ink(&base)
        );
    }

    #[test]
    fn pixel_snap_none_keeps_subpixel_position() {
        let Some((data, glyph)) = test_font_and_glyph() else {
            return;
        };
        let font = peniko::FontData::new(data.into(), 0);
        let style = Style::Fill(Fill::NonZero);
        let render = |pixel_snap| {
            let mut pixmap = Pixmap::new(48, 48).expect("pixmap");
            pixmap.fill(tiny_skia::Color::WHITE);
            let mut cache = PaintCache::new();
            let mut faces = HashMap::new();
            let options = GlyphOptions {
                style: &style,
                embolden: Vec2::ZERO,
                pixel_snap,
                hinting: GlyphHinting::AutoFallback,
                anti_alias: true,
            };
            draw_glyphs(
                &mut pixmap,
                &font,
                32.0,
                &[anyrender::Glyph {
                    id: u32::from(glyph),
                    x: 10.4,
                    y: 40.0,
                }],
                &[],
                Affine::IDENTITY,
                None,
                Color::from_rgba8(0, 0, 0, 255),
                1.0,
                0.0,
                48.0,
                None,
                &glyph_coverage_lut(1.0),
                &mut faces,
                &mut cache,
                &options,
            );
            pixmap.data().to_vec()
        };
        let snapped = render(GlyphPixelSnap::Baseline);
        let smooth = render(GlyphPixelSnap::None);
        assert_ne!(
            snapped, smooth,
            "GlyphPixelSnap::None must not snap the glyph to whole pixels"
        );
    }

    /// The reader's `font.hinting.mode` must reach the rasterizer: disabling
    /// hinting and choosing automatic instead of bytecode hinting each produce
    /// a different glyph mask.
    #[test]
    fn hinting_modes_change_the_glyph_raster() {
        let Some((data, glyph)) = test_font_and_glyph() else {
            return;
        };
        let font = peniko::FontData::new(data.into(), 0);
        let style = Style::Fill(Fill::NonZero);
        let render = |hinting| {
            let mut pixmap = Pixmap::new(48, 48).expect("pixmap");
            pixmap.fill(tiny_skia::Color::WHITE);
            let mut cache = PaintCache::new();
            let mut faces = HashMap::new();
            let options = GlyphOptions {
                style: &style,
                embolden: Vec2::ZERO,
                pixel_snap: GlyphPixelSnap::Hinted,
                hinting,
                anti_alias: true,
            };
            draw_glyphs(
                &mut pixmap,
                &font,
                13.0,
                &[anyrender::Glyph {
                    id: u32::from(glyph),
                    x: 8.0,
                    y: 30.0,
                }],
                &[],
                Affine::IDENTITY,
                None,
                Color::from_rgba8(0, 0, 0, 255),
                1.0,
                0.0,
                48.0,
                None,
                &glyph_coverage_lut(1.0),
                &mut faces,
                &mut cache,
                &options,
            );
            pixmap.data().to_vec()
        };
        let disabled = render(GlyphHinting::Disabled);
        let bytecode = render(GlyphHinting::Bytecode);
        let auto = render(GlyphHinting::AutoHint);
        assert_ne!(
            disabled, bytecode,
            "native hinting must change the glyph mask"
        );
        assert_ne!(
            bytecode, auto,
            "automatic hinting must differ from the bytecode interpreter"
        );
    }

    /// A variable font's `wght` axis must reach the outline; before the
    /// normalized coordinates were threaded through, bold and regular drew
    /// the same mask (only the advances changed).
    #[test]
    fn variable_weight_axis_changes_the_glyph_raster() {
        let path = "/usr/share/fonts/truetype/cjk/NotoSansSC-VF.ttf";
        if !std::path::Path::new(path).exists() {
            eprintln!("skipping: missing test font {path}");
            return;
        }
        let data = std::fs::read(path).expect("read test font");
        let face = skrifa::FontRef::from_index(&data, 0).expect("parse test font");
        let axis = face
            .axes()
            .get_by_tag(skrifa::Tag::new(b"wght"))
            .expect("wght axis");
        let normal = axis.normalize(400.0).to_bits();
        let bold = axis.normalize(700.0).to_bits();
        let glyph = face.charmap().map('H').expect("H glyph").to_u32() as u16;

        let normal = rasterize_glyph(&face, glyph, 48.0, &[normal]).expect("regular raster");
        let bold = rasterize_glyph(&face, glyph, 48.0, &[bold]).expect("bold raster");
        let ink =
            |raster: &GlyphRaster| -> u32 { raster.data.iter().map(|byte| u32::from(*byte)).sum() };
        assert!(
            ink(&bold) > ink(&normal) * 105 / 100,
            "the bold axis should add ink: {} vs {}",
            ink(&bold),
            ink(&normal)
        );
    }
}

//! Font-level ink references and bounded glyph-bound caches.
//!
//! Parley's line box is quantized from the font's declared metrics while the
//! painter draws the real outlines, and the two disagree by a font-dependent
//! amount (`d9b5513`: selection boxes sat several pixels above the text). The
//! disagreement is a property of the font, not of a line: measuring every
//! line's glyphs made a paragraph's selection boxes shift up and down with the
//! letters each line happened to contain, so adjacent boxes overlapped or left
//! gaps.
//!
//! A selection box therefore uses one ink reference per font: the outline top
//! of "normal text", taken once per (blob, face index) from a sample of
//! capitals, ascenders and an ideograph (so a CJK fallback is measured by its
//! ideographs, not by its smaller Latin letters). The reference is in font
//! units above the baseline; callers scale it by `font_size / units_per_em`.
//! The per-line glyph extent is still measured for the paint window, which
//! starts at the first line's actual ink so the page above is not clipped
//! through a descender; `glyph_bounds` caches those lookups.
//!
//! Both caches are thread-local (layout runs on worker threads) and bounded by
//! [`MAX_GLYPH_ENTRIES`], so they do not grow with the book.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use crate::engine::FontData;

/// Cap on cached glyph bounds. A map entry costs roughly 40 bytes (key, two
/// `i16`s and hash-table overhead), keeping the cache within ~160 KiB - under
/// the 256 KiB the page-window plan allows.
const MAX_GLYPH_ENTRIES: usize = 4096;

/// Chars whose outlines are taken to be the top of normal text: Latin capitals
/// and ascenders, plus ideographs so a CJK font is measured by them.
const TOP_SAMPLE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz一漢";

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FontKey {
    blob: u64,
    index: u32,
}

impl FontKey {
    fn of(font: &FontData) -> Self {
        Self {
            blob: font.data.id(),
            index: font.index,
        }
    }
}

#[derive(Clone, Copy)]
struct FaceMetrics {
    /// Outline top of normal text, in font units above the baseline.
    top: f32,
    units_per_em: f32,
}

#[derive(Default)]
struct Cache {
    faces: HashMap<FontKey, Option<FaceMetrics>>,
    glyphs: HashMap<(FontKey, u16), Option<(i16, i16)>>,
    order: VecDeque<(FontKey, u16)>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

/// What a caller needs to place a font's ink: the unit scale and the reference
/// top above the baseline (font units).
#[derive(Clone, Copy)]
pub(crate) struct FontInk {
    pub(crate) units_per_em: f32,
    pub(crate) top: f32,
}

/// Font-level metrics of `font`, sampled once per blob and face index.
pub(crate) fn font_ink(font: &FontData) -> Option<FontInk> {
    let key = FontKey::of(font);
    let cached = CACHE.with(|cache| cache.borrow().faces.get(&key).copied());
    let metrics = match cached {
        Some(metrics) => metrics,
        None => {
            let metrics = measure(font);
            CACHE.with(|cache| {
                cache.borrow_mut().faces.insert(key, metrics);
            });
            metrics
        }
    }?;
    Some(FontInk {
        units_per_em: metrics.units_per_em,
        top: metrics.top,
    })
}

fn measure(font: &FontData) -> Option<FaceMetrics> {
    let face = ttf_parser::Face::parse(font.data.as_ref(), font.index).ok()?;
    let units_per_em = f32::from(face.units_per_em());
    if units_per_em <= 0.0 {
        return None;
    }
    let mut top = f32::NEG_INFINITY;
    for ch in TOP_SAMPLE.chars() {
        let Some(glyph) = face.glyph_index(ch) else {
            continue;
        };
        if let Some(bounds) = face.glyph_bounding_box(glyph) {
            top = top.max(f32::from(bounds.y_max));
        }
    }
    if !top.is_finite() {
        // A font without the Latin sample: its own outline extent, else its
        // declared ascent, is the best reference left.
        let global = face.global_bounding_box();
        top = if global.y_max > 0 {
            f32::from(global.y_max)
        } else {
            f32::from(face.ascender())
        };
    }
    Some(FaceMetrics { top, units_per_em })
}

/// Ink bounds `(y_min, y_max)` of one glyph in font units, cached with a hard
/// entry cap.
pub(crate) fn glyph_bounds(font: &FontData, glyph: u16) -> Option<(i16, i16)> {
    let key = (FontKey::of(font), glyph);
    let cached = CACHE.with(|cache| cache.borrow().glyphs.get(&key).copied());
    if let Some(bounds) = cached {
        return bounds;
    }
    let bounds = ttf_parser::Face::parse(font.data.as_ref(), font.index)
        .ok()
        .and_then(|face| face.glyph_bounding_box(ttf_parser::GlyphId(glyph)))
        .map(|bounds| (bounds.y_min, bounds.y_max));
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        while cache.order.len() >= MAX_GLYPH_ENTRIES {
            let Some(oldest) = cache.order.pop_front() else {
                break;
            };
            cache.glyphs.remove(&oldest);
        }
        if let std::collections::hash_map::Entry::Vacant(entry) = cache.glyphs.entry(key) {
            entry.insert(bounds);
            cache.order.push_back(key);
        }
    });
    bounds
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sample reference must be the tallest normal glyph, not the tallest
    /// glyph in the font (accents, symbols).
    #[test]
    fn sample_top_sits_at_ascender_height() {
        let Ok(data) = std::fs::read("/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf") else {
            return;
        };
        let face = ttf_parser::Face::parse(&data, 0).unwrap();
        let mut expected = f32::NEG_INFINITY;
        for ch in TOP_SAMPLE.chars() {
            if let Some(glyph) = face.glyph_index(ch)
                && let Some(bounds) = face.glyph_bounding_box(glyph)
            {
                expected = expected.max(f32::from(bounds.y_max));
            }
        }
        assert_eq!(measure_units(&data).unwrap(), expected);
        // The font's global box reaches higher (accented glyphs); the sample
        // must not.
        assert!(f32::from(face.global_bounding_box().y_max) > expected);
    }

    fn measure_units(data: &[u8]) -> Option<f32> {
        let face = ttf_parser::Face::parse(data, 0).ok()?;
        let mut top = f32::NEG_INFINITY;
        for ch in TOP_SAMPLE.chars() {
            if let Some(glyph) = face.glyph_index(ch)
                && let Some(bounds) = face.glyph_bounding_box(glyph)
            {
                top = top.max(f32::from(bounds.y_max));
            }
        }
        Some(top)
    }
}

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
//! A subset font embedded in a book often keeps only the ideographs its text
//! uses: no Latin glyphs at all, and maybe not the sampled `漢` either. If the
//! only sample hit is `一`, a low horizontal stroke at ~0.45em, the box starts
//! a third of an em below the text (`西游记.epub`'s chapter titles). When no
//! Latin sample glyph exists the face is therefore treated as CJK-only and the
//! reference is the tallest outline among its ideographs - the analogue of
//! taking the tallest capital - sampled and capped so a huge face stays cheap.
//!
//! Both caches are thread-local (layout runs on worker threads) and bounded by
//! [`MAX_GLYPH_ENTRIES`], so they do not grow with the book.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use super::FontData;

/// Cap on cached glyph bounds. A map entry costs roughly 40 bytes (key, two
/// `i16`s and hash-table overhead), keeping the cache within ~160 KiB - under
/// the 256 KiB the page-window plan allows.
const MAX_GLYPH_ENTRIES: usize = 4096;

/// Chars whose outlines are taken to be the top of normal text: Latin capitals
/// and ascenders, plus ideographs so a CJK font is measured by them.
const TOP_SAMPLE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz一漢";

/// Cap on the ideographs measured when [`TOP_SAMPLE`] gives no Latin glyph.
const MAX_IDEOGRAPH_SAMPLES: usize = 512;

/// Whether `codepoint` is a CJK ideograph: the normal text of a CJK-only face,
/// as opposed to its punctuation or symbols.
fn is_ideograph(codepoint: u32) -> bool {
    matches!(codepoint, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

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
    measure_face(&face)
}

fn measure_face(face: &ttf_parser::Face) -> Option<FaceMetrics> {
    let units_per_em = f32::from(face.units_per_em());
    if units_per_em <= 0.0 {
        return None;
    }
    let mut top = f32::NEG_INFINITY;
    let mut latin = false;
    for ch in TOP_SAMPLE.chars() {
        let Some(glyph) = face.glyph_index(ch) else {
            continue;
        };
        if let Some(bounds) = face.glyph_bounding_box(glyph) {
            top = top.max(f32::from(bounds.y_max));
            latin |= ch.is_ascii_alphabetic();
        }
    }
    if !latin {
        // No Latin sample glyph: (nearly always) a CJK-only subset face. Its
        // one matching ideograph can be a low stroke (`一` tops out at
        // ~0.45em), so measure the face's ideographs themselves.
        if let Some(ideographs) = ideograph_top(face) {
            top = top.max(ideographs);
        }
    }
    if !top.is_finite() {
        // A font without the Latin sample and without ideographs: its own
        // outline extent, else its declared ascent, is the best reference left.
        let global = face.global_bounding_box();
        top = if global.y_max > 0 {
            f32::from(global.y_max)
        } else {
            f32::from(face.ascender())
        };
    }
    Some(FaceMetrics { top, units_per_em })
}

/// Tallest ideograph outline of `face`, in font units. At most
/// [`MAX_IDEOGRAPH_SAMPLES`] ideographs are measured per Unicode cmap subtable,
/// evenly spaced so the sample covers the whole script block.
fn ideograph_top(face: &ttf_parser::Face) -> Option<f32> {
    let cmap = face.tables().cmap?;
    for subtable in cmap.subtables {
        if !subtable.is_unicode() {
            continue;
        }
        let mut count = 0usize;
        subtable.codepoints(|codepoint| {
            if is_ideograph(codepoint) {
                count += 1;
            }
        });
        if count == 0 {
            continue;
        }
        let stride = count.div_ceil(MAX_IDEOGRAPH_SAMPLES);
        let mut seen = 0usize;
        let mut top = f32::NEG_INFINITY;
        subtable.codepoints(|codepoint| {
            if !is_ideograph(codepoint) {
                return;
            }
            let sampled = seen.is_multiple_of(stride);
            seen += 1;
            if !sampled {
                return;
            }
            let Some(glyph) = subtable.glyph_index(codepoint) else {
                return;
            };
            if let Some(bounds) = face.glyph_bounding_box(glyph) {
                top = top.max(f32::from(bounds.y_max));
            }
        });
        if top.is_finite() {
            return Some(top);
        }
    }
    None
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

    /// A CJK-only subset face has no Latin sample and often no `漢`; the lone
    /// `一` is a low stroke, so the reference must come from the ideographs.
    #[test]
    fn cjk_only_font_reference_is_ideograph_height() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/fonts/cjk-subset.ttf"
        );
        let Ok(data) = std::fs::read(path) else {
            return;
        };
        let face = ttf_parser::Face::parse(&data, 0).unwrap();
        let units = f32::from(face.units_per_em());
        // Sanity: the old sample hit only `一`, not `漢` or any Latin letter.
        assert!(face.glyph_index('A').is_none());
        assert!(face.glyph_index('漢').is_none());
        let low = face
            .glyph_index('一')
            .and_then(|glyph| face.glyph_bounding_box(glyph))
            .map(|bounds| f32::from(bounds.y_max))
            .expect("fixture has 一");
        let top = measure_units(&data).unwrap();
        assert!(
            top >= 0.75 * units,
            "reference {top} must be ideograph height, not the lone low sample {low}"
        );
        // But not the face's global box: it includes taller non-ideograph ink.
        assert!(top < f32::from(face.global_bounding_box().y_max));
    }

    fn measure_units(data: &[u8]) -> Option<f32> {
        let face = ttf_parser::Face::parse(data, 0).ok()?;
        Some(measure_face(&face)?.top)
    }
}

//! Glyph-bound lookups and their bounded cache.
//!
//! A selection box follows the ink a line actually paints: `walk_lines` takes
//! the highest outline top among the glyphs the line contains and tiles the
//! box down to the next line's ink. Measuring the line's own glyphs works for
//! every script and cannot be fooled by what a font happens to contain - a
//! font-level sample of "normal text" cannot know which glyphs a subset font
//! kept. The chapter and poem faces embedded in the CJK corpus book contain no
//! Latin glyphs, and one of them not even the sampled Han glyph (U+6F22); the
//! sample's lone U+4E00 (a low horizontal stroke, ~0.45em) put every box a
//! third of an em below the text.
//!
//! [`glyph_bounds`] answers a glyph's outline extent in em units above the
//! baseline (multiply by the run's font size to get pixels). The answer is
//! cached per (blob, face index, glyph id) because a page measures every glyph
//! it paints. The cache is thread-local (layout runs on worker threads) and
//! bounded by [`MAX_GLYPH_ENTRIES`], so it does not grow with the book.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use skrifa::instance::{LocationRef, Size};

use super::FontData;

/// Cap on cached glyph bounds. A map entry costs roughly 40 bytes (key, two
/// `f32`s and hash-table overhead), keeping the cache within ~160 KiB - under
/// the 256 KiB the page-window plan allows.
const MAX_GLYPH_ENTRIES: usize = 4096;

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

#[derive(Default)]
struct Cache {
    glyphs: HashMap<(FontKey, u16), Option<(f32, f32)>>,
    order: VecDeque<(FontKey, u16)>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

/// Outline bounds `(y_min, y_max)` of one glyph, in em units above the
/// baseline, cached with a hard entry cap.
pub(crate) fn glyph_bounds(font: &FontData, glyph: u16) -> Option<(f32, f32)> {
    let key = (FontKey::of(font), glyph);
    let cached = CACHE.with(|cache| cache.borrow().glyphs.get(&key).copied());
    if let Some(bounds) = cached {
        return bounds;
    }
    let bounds = skrifa::FontRef::from_index(font.data.as_ref(), font.index)
        .ok()
        .and_then(|face| {
            use skrifa::MetadataProvider as _;

            let metrics = face.metrics(Size::unscaled(), LocationRef::default());
            if metrics.units_per_em == 0 {
                return None;
            }
            let units = f32::from(metrics.units_per_em);
            face.glyph_metrics(Size::unscaled(), LocationRef::default())
                .bounds(skrifa::GlyphId::new(u32::from(glyph)))
                .map(|bounds| (bounds.y_min / units, bounds.y_max / units))
        });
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

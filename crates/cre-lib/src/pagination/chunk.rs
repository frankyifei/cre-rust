//! A chunk's source HTML and the layout it produces.
//!
//! These types sit below `Document` and `PageTable`: a chunk's HTML is input
//! to layout, and a chunk's layout is what the page table flattens into pages.
//! Keeping them here lets `page_table` store and read these values without
//! importing the `Document` facade at the crate root.

use std::collections::HashMap;

use crate::NodeKey;
use anyhow::Context;

use crate::pagination::windows::PageWindow;
use cre_book::html::attr_value;

/// The DOM node a stored line belongs to.
///
/// This is the engine-neutral key, not Blitz's id: the search and XPointer
/// paths look a line up by node, and a chunk's DOM is dropped once its pages
/// exist, so the key is the only thing that has to outlive it. Conversions
/// live in `engine/`.
pub(crate) type BlockId = NodeKey;

/// One line's place in the book: the text node holding its first character, the
/// offset in it and the 0-based local page. Kept XPointer-free on purpose: a
/// path is only built for the first line of each page.
#[derive(Clone)]
pub(crate) struct LineEntry {
    pub(crate) block: BlockId,
    /// Byte offset of the line's first character in the block's layout text.
    pub(crate) offset: u32,
    pub(crate) page: usize,
}

// C4: the page index must not grow. One entry is a key, a byte offset and a
// page number: 24 B on 64-bit, 16 B on 32-bit.
const _: () = {
    let expected = if core::mem::size_of::<usize>() == 8 {
        24
    } else {
        16
    };
    assert!(core::mem::size_of::<LineEntry>() == expected);
};

/// A spine section carried by a chunk's HTML, read from the markup rather than
/// from a layout.
///
/// It is the chunk → `DocFragment` map an XPointer needs, and it is available
/// before the chunk has ever been laid out. That matters when a book is opened
/// lazily: the reader restores its position (an XPointer) before the chunk that
/// holds it has been laid out, and the jump would otherwise have no map.
#[derive(Clone, Debug)]
pub(crate) struct SpineSection {
    /// XPointer section number (`data-spine-index + 1`, see
    /// `reading::xpointer::spine_index_for_node`).
    pub(crate) slot: u32,
    /// Value the XPointer text uses for this section.
    pub(crate) real: u32,
    /// Resource path of the section, used to give a TOC entry a page before its
    /// chunk is laid out.
    pub(crate) href: Option<String>,
}

/// One chunk's generated HTML, kept compressed.
///
/// A large text book keeps the generated HTML of every chunk so a settings
/// change can re-lay the book out without re-reading and re-splitting it. That
/// copy is about the size of the book's text, which is tens of megabytes for a
/// big novel, so each chunk is stored as an LZ4 block and decompressed only
/// when that chunk is laid out (including a TOC jump straight to it). The
/// compressor is fast enough that a layout does not notice it.
pub(crate) struct ChunkSource {
    pub(crate) compressed: Vec<u8>,
    /// Uncompressed length, which the layout uses for its estimates.
    pub(crate) text_len: usize,
    /// `<img`/`<image` occurrences, used to pick the probe chunk.
    pub(crate) images: usize,
    /// Sections in this chunk, in document order.
    pub(crate) spine: Vec<SpineSection>,
}

impl ChunkSource {
    pub(crate) fn new(html: String) -> Self {
        let images = html
            .match_indices("<img")
            .count()
            .saturating_add(html.match_indices("<image").count());
        let text_len = html.len();
        let spine = scan_spine_sections(&html);
        let mut compressed = lz4_flex::compress_prepend_size(html.as_bytes());
        compressed.shrink_to_fit();
        Self {
            compressed,
            text_len,
            images,
            spine,
        }
    }

    /// Fails loudly: the block was produced by `new` a moment earlier, so an
    /// error here is a bug, and a silently empty chunk would show as a blank
    /// book instead of a diagnosable failure.
    pub(crate) fn text(&self) -> anyhow::Result<String> {
        let bytes = lz4_flex::decompress_size_prepended(&self.compressed)
            .context("decompress chunk HTML")?;
        String::from_utf8(bytes).context("chunk HTML is not UTF-8")
    }
}

/// Reads the spine sections a chunk's HTML carries, without parsing it.
///
/// The generators wrap every spine document in a `<section>` that names its
/// `DocFragment`; that markup is what an XPointer needs to find the chunk it
/// points into, so it must be known before the chunk has a layout (a lazily
/// opened book restores its position first). Scanning the attributes is the
/// same information [`collect_spine_chunks`] used to gather from the parsed
/// DOM, at string-search cost instead of a layout.
pub(crate) fn scan_spine_sections(html: &str) -> Vec<SpineSection> {
    const NEEDLE: &str = "data-spine-index=\"";
    let mut sections: Vec<SpineSection> = Vec::new();
    let mut rest = html;
    while let Some(position) = rest.find(NEEDLE) {
        let after = &rest[position + NEEDLE.len()..];
        let Some(quote) = after.find('"') else {
            break;
        };
        let Ok(index) = after[..quote].parse::<u32>() else {
            rest = after;
            continue;
        };
        // The other attributes live in the same tag; look them up there.
        let tag_start = rest[..position].rfind('<').unwrap_or(0);
        let tag_end = rest[position..]
            .find('>')
            .map(|offset| position + offset)
            .unwrap_or(rest.len());
        let tag = &rest[tag_start..tag_end];
        let slot = index + 1;
        let real = attr_value(tag, "data-spine-real-index")
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(slot);
        let href = attr_value(tag, "data-spine-href");
        if !sections.iter().any(|section| section.slot == slot) {
            sections.push(SpineSection { slot, real, href });
        }
        rest = &rest[tag_end.max(position + NEEDLE.len())..];
        if rest.is_empty() {
            break;
        }
    }
    sections
}

/// One chunk's layout, in the chunk's own coordinates.
///
/// Keeping this per chunk (instead of only the flattened page list) is what
/// makes a settings change cheap: the chunks that are not being read keep their
/// pages as a provisional page list and are laid out again only when they are
/// needed, like crengine's `ldomDocument::partialRender` for a `DocFragment`.
pub(crate) struct ChunkLayout {
    pub(crate) pages: Vec<LocalPage>,
    /// Every line of the chunk, sorted in document order (by text node id, then
    /// offset) — the key page lookup binary-searches.
    pub(crate) lines: Vec<LineEntry>,
    /// Page-start XPointer per local page.
    pub(crate) xpointers: Vec<Option<String>>,
    /// Anchors found in this chunk, to a 0-based local page.
    pub(crate) href_pages: HashMap<(String, Option<String>), usize>,
    pub(crate) line_count: usize,
    pub(crate) max_flow: i64,
}

pub(crate) struct LocalPage {
    pub(crate) window: PageWindow,
    pub(crate) render_height: f32,
    pub(crate) page_flow: i64,
}

impl ChunkLayout {
    /// Rescales a provisional page list to `target` pages.
    ///
    /// Used after a settings change so the page count of the chunks that are not
    /// laid out yet stays in the right ballpark; the pages themselves are
    /// redone as soon as the chunk is read. Entries are sampled from the old
    /// list, which keeps their order (and therefore XPointer ordering) intact.
    pub(crate) fn resample(&mut self, target: usize) {
        let current = self.pages.len();
        if current == 0 || target == 0 || target == current {
            return;
        }
        let mut pages = Vec::with_capacity(target);
        let mut xpointers = Vec::with_capacity(target);
        for index in 0..target {
            let source = index * current / target;
            let page = &self.pages[source];
            pages.push(LocalPage {
                window: page.window,
                render_height: page.render_height,
                page_flow: page.page_flow,
            });
            xpointers.push(self.xpointers.get(source).cloned().flatten());
        }
        for local_page in self.href_pages.values_mut() {
            *local_page = (*local_page * target / current).min(target - 1);
        }
        self.pages = pages;
        self.xpointers = xpointers;
    }
}

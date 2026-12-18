use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod document;
mod dom;
mod engine;
mod geometry;
mod layout;
mod net;
mod pagination;
mod paint;
mod reading;
mod support;
#[cfg(test)]
mod testing;

pub(crate) use engine::*;

use crate::pagination::page_table::{PageMeta, PageTable};
use anyhow::{Context, Result, bail};
use cre_book::chunk::{available_memory_bytes, chunk_budgets, stream_single_document_chunks};
use cre_book::memory::MemoryPolicy;
use cre_book::normalize_path;
use cre_book::{GeneratedResources, MapResources, ResourceSource, generated_resource};
use cre_epub::{EpubBook, HtmlOptions, PageMapItem as RawPageMapItem, TocItem as RawTocItem};
use cre_fb2::{Fb2Book, Fb2HtmlOptions, Fb3Book, Fb3HtmlOptions};
use cre_kf8::{Kf8Book, Kf8HtmlOptions};
use cre_markdown::{MarkdownBook, MarkdownHtmlOptions};
use cre_mobi::{MobiBook, MobiHtmlOptions};
use cre_paint::render_page as paint_page;
use cre_paint::render_page_cached as paint_page_cached;
use cre_paint::render_page_rgba as paint_page_rgba;
use net::{EmptyNet, EpubNet, FileNet, MapNet};

pub use cre_paint::{ColorPageBitmap, GlyphHinting, PageBitmap};
use cre_text::{TextBook, TextHtmlOptions};
type ClippedLine = (usize, usize, TextBox, usize, usize);

use percent_encoding::percent_decode_str;

pub mod fonts;

pub use support::memory_report::LowMemory;

pub use crate::pagination::position::{
    PathSegment, TextPosition, XPointerRange, parse_text_position,
};

const SEARCH_FLAGS_CASE_INSENSITIVE: i32 = 1 << 1;
const SEARCH_FLAGS_COMMENTS: i32 = 1 << 2;
const SEARCH_FLAGS_MULTILINE: i32 = 1 << 3;
const SEARCH_FLAGS_LITERAL: i32 = 1 << 4;
const SEARCH_FLAGS_DOTALL: i32 = 1 << 5;

/// Chunk HTML above which opening lays out the first chunk only.
///
/// The open-time pass is proportional to this. Measured on x86_64 release:
/// 1.7 MB of chunk HTML (18 chunks) lays out in ~0.25 s, 25 MB (268 chunks) in
/// 6.1 s; a PW2 takes roughly 4-6x that. Below this threshold the whole book is
/// laid out at open, which keeps page numbers exact from the first draw and
/// costs at most a second on the device; above it the reader gets the first page
/// in a fraction of the time and the rest arrives in the background.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentFormat {
    Epub,
    Fb2,
    Txt,
    Html,
    /// Markdown (`.md`, `.markdown`), rendered through comrak to HTML.
    Markdown,
    /// MOBI 6 (`.mobi`, `.prc`, and `.azw` files with a MOBI 6 payload).
    Mobi,
    /// KF8 (`.azw3`, and `.azw` files with a KF8 payload).
    Azw3,
    /// A standalone SVG document (`.svg`), laid out as a one-page inline SVG.
    Svg,
    // Formats KOReader registers with crengine that are recognised but not
    // implemented yet. Opening one fails with a clear error instead of being
    // mistaken for another container.
    Fb3,
    Doc,
    /// `.docx` and `.docm` (crengine reports both as DOCX).
    Docx,
    Odt,
    Rtf,
    Chm,
}

#[derive(Clone, Debug)]
pub struct DocumentMetadata {
    pub format: DocumentFormat,
    pub title: Option<String>,
    pub creator: Option<String>,
    pub language: Option<String>,
    pub series: Option<String>,
    pub description: Option<String>,
    pub keywords: Option<String>,
    pub identifiers: Option<String>,
    pub item_count: usize,
}

#[derive(Clone, Debug)]
pub struct DocumentOptions {
    pub width: u32,
    pub height: u32,
    /// Kept for the API (and for the reader's cache key): it used to be the
    /// layout viewport's height, which made viewport units resolve against the
    /// whole chunk. The layout viewport is the page now, see
    /// `create_document`.
    pub layout_height: u32,
    pub page_margin: f32,
    pub font_size: f32,
    pub font_path: Option<PathBuf>,
    /// Family the reader selected. A font file can be a collection (TTC/OTC)
    /// holding several families, so the path alone does not say which face to
    /// use; this name is put first in the generic family lists, which is how the
    /// generators' `serif`/`sans-serif` resolve to it.
    pub font_family: Option<String>,
    pub fallback_font_paths: Vec<PathBuf>,
    pub stylesheet: Option<String>,
    pub embedded_styles_enabled: bool,
    pub viewport_scale: f32,
}

impl Default for DocumentOptions {
    fn default() -> Self {
        Self {
            width: 600,
            height: 800,
            layout_height: 100_000,
            page_margin: 32.0,
            font_size: 18.0,
            font_path: None,
            font_family: None,
            fallback_font_paths: Vec::new(),
            stylesheet: None,
            embedded_styles_enabled: true,
            viewport_scale: 1.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TocEntry {
    pub title: String,
    pub href: String,
    pub depth: usize,
    pub page: Option<usize>,
    pub xpointer: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    pub text: String,
    pub page: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl TextBox {
    /// Whether the point lies on this box. Horizontally both edges count; the
    /// bottom edge does not, so a point on the line between two stacked boxes
    /// belongs to the lower one only and the answer never depends on which box
    /// is tested first.
    pub(crate) fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

/// A byte range on one rendered line, used to build its box with parley's
/// selection geometry.
struct WordSpan<'a> {
    page: usize,
    line_index: usize,
    line: &'a TextBox,
    start_byte: usize,
    end_byte: usize,
    text: &'a str,
}

/// A word found while scanning, before its box is built (building the box
/// borrows the active chunk again, which cannot happen inside the scan).
struct PendingWord {
    page: usize,
    line_index: usize,
    line: TextBox,
    start_byte: usize,
    end_byte: usize,
    start: TextPosition,
    end: Option<TextPosition>,
}

/// The four page margins, in device pixels.
///
/// `DocumentOptions::page_margin` only carries the top one (it predates the
/// reader telling us all four). The reader installs the real values with
/// [`Document::set_page_margins`]; a caller that never does keeps the uniform
/// margin for every side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageMargins {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    /// Set by [`Document::set_page_margins`]: the caller configured the margins,
    /// so they replace the padding the format generator baked into the chunk.
    explicit: bool,
}

impl PageMargins {
    /// All four sides at `margin`, as a caller that only knows one margin.
    pub fn uniform(margin: f32) -> Self {
        Self {
            left: margin,
            top: margin,
            right: margin,
            bottom: margin,
            explicit: false,
        }
    }

    /// Four margins from a reader, which replace the generated padding.
    pub fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
            explicit: true,
        }
    }

    /// True when the caller configured the margins (rather than them coming
    /// from `DocumentOptions::page_margin`).
    pub fn is_explicit(&self) -> bool {
        self.explicit
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PagePosition {
    pub page: usize,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    pub page: usize,
    pub xpointer_range: XPointerRange,
    pub rects: Vec<TextBox>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HitResult {
    pub page: usize,
    pub text_position: TextPosition,
    pub text: String,
    pub rect: TextBox,
    pub link: Option<String>,
    point: PagePosition,
    line_index: usize,
    byte_offset: usize,
    /// Word range around the hit point, from parley's `Selection::word_from_point`
    /// (byte offsets relative to the line's layout text).
    word_range: Option<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub text: String,
    pub xpointer_range: XPointerRange,
    pub rects: Vec<TextBox>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WordHit {
    pub text: String,
    pub xpointer_range: XPointerRange,
    pub rects: Vec<TextBox>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageLink {
    pub href: String,
    pub internal: bool,
    pub rects: Vec<TextBox>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageMapEntry {
    pub page: usize,
    pub xpointer: Option<String>,
    pub doc_y: i64,
    pub label: String,
}

#[derive(Debug)]
pub(crate) struct LineBox {
    pub(crate) node_id: NodeKey,
    pub(crate) text_start: usize,
    pub(crate) text_end: usize,
    pub(crate) source_element_id: Option<NodeKey>,
    pub(crate) left: f32,
    pub(crate) right: f32,
    pub(crate) top: f32,
    pub(crate) visual_top: f32,
    pub(crate) bottom: f32,
    /// Top of the line's actual glyph ink, in document coordinates. Parley's
    /// quantized line box can sit several pixels above the painted glyphs for
    /// fonts whose metrics differ from their outlines; measuring the glyphs
    /// the line contains is right for any script. The selection box starts
    /// here, and a text page's paint window too, so the page above is not
    /// clipped through a descender.
    pub(crate) ink_top: f32,
    /// Bottom of the line's actual glyph ink. A descender can reach below the
    /// metric line box, so this is not `bottom`.
    pub(crate) ink_bottom: f32,
    /// Bottom of the selection box: the next line's `ink_top`, so adjacent
    /// boxes meet exactly; the last line of a block uses the metric line
    /// height instead.
    pub(crate) select_bottom: f32,
    /// Vertical extent of the element's own box when it is smaller than the
    /// line. A MathML token is an inline-block glyph inside the formula's line,
    /// so its selection box is the glyph, not the whole formula.
    pub(crate) box_top: f32,
    pub(crate) box_bottom: f32,
    /// Inside `<span class="cre-math">`: the tokens of one formula are joined
    /// into one run of text instead of one line each.
    pub(crate) math: bool,
    /// The `.cre-math` block itself: its lines are the formula's real lines.
    pub(crate) math_root: bool,
    /// Ordering key for text extraction: the formula's line for a math token
    /// (whose own line top differs by a few pixels), the line top otherwise.
    pub(crate) sort_top: f32,
}

/// Where a page starts; defined by the pagination module, which owns the rules.
pub(crate) use crate::pagination::chunk::{ChunkLayout, ChunkSource, LineEntry, LocalPage};
pub(crate) use crate::pagination::windows::PageWindow;

struct TocAnchorId {
    resource: String,
    fragment: Option<String>,
    node_id: NodeKey,
}

/// What one laid-out chunk is measured to cost, per byte of generated HTML.
///
/// Chunk-sized layouts measure about 50 B/B (128 KB of plain text -> 7 MB,
/// 512 KB -> 25.8 MB), far below the whole-book 128 B/B: a chunk's computed
/// styles and line boxes do not grow with the book. The low-memory check and
/// the worker estimate use this figure, so a book is not refused because its
/// chunks were priced as whole documents.
const CHUNK_DOM_BYTES_PER_HTML_BYTE: usize = cre_book::memory::WIDE.chunk_dom_bytes_per_html_byte;

/// Decoded image bytes that live next to one chunk's DOM on the in-memory
/// resource path (MOBI, AZW3/KF8, FB2).
///
/// Blitz is served a transparent SVG that carries the intrinsic size for every
/// raster `<img>` (see `docs/IMAGES.md`), so laying a chunk out decodes no
/// image bytes; the pictures are decoded with DCT scaling when they are
/// painted. The map's own bytes are already resident when the memory check
/// runs, so counting them again would refuse books that open with room to
/// spare (measured: an AZW3 refused at 38 MB while its open peaked at 35 MB).
const MAP_CHUNK_IMAGE_BYTES: u64 = 0;

/// Collects what [`Document::build_from_sources`] needs while a format that is
/// generated as one document (MOBI, AZW3/KF8, FB2) streams its chunks.
///
/// This is the same work the EPUB callback does: fixed-layout detection and
/// the `<img>` keys that may become size placeholders.
struct ChunkSink {
    sources: Vec<ChunkSource>,
    fixed_layouts: Vec<Option<FixedLayout>>,
    content_images: Vec<String>,
}

impl ChunkSink {
    fn new() -> Self {
        Self {
            sources: Vec::new(),
            fixed_layouts: Vec::new(),
            content_images: Vec::new(),
        }
    }

    fn push(&mut self, html: String) -> Result<()> {
        self.fixed_layouts.push(parse_fixed_layout(&html));
        self.content_images
            .extend(cre_book::image_sources_in(&html));
        self.sources.push(ChunkSource::new(html));
        Ok(())
    }
}

struct ActiveChunk {
    index: usize,
    doc: EngineDoc,
    /// Ids of the chunk's `<img>` elements, in document order. The set is
    /// fixed while the chunk is active, and per-page rendering used to walk
    /// the whole DOM to rediscover it for every page.
    image_nodes: Vec<NodeKey>,
    lines: Vec<LineBox>,
    page_starts: Vec<PageWindow>,
    /// Layout maps of recently queried blocks; see `crate::reading::xpointer::TextMapCache`.
    layout_maps: crate::reading::xpointer::TextMapCache,
    /// Text nodes that took part in a block's inline layout. Hidden nodes
    /// (`display: none`) are not in here, so text navigation never moves into
    /// text that is not rendered.
    rendered_text_nodes: std::collections::HashSet<NodeKey>,
}

#[derive(Clone)]
struct PageImage {
    bitmap: Arc<PageBitmap>,
    image_count: usize,
    image_surface: usize,
}

/// One page kept alive for scroll viewport compositing.
///
/// The global page cache only holds two pages, which is enough for page view
/// but thrashes when a viewport spans three short pages. Scroll keeps its own
/// small set, so a redraw at the same viewport top does not re-render pages.
#[derive(Clone)]
struct ScrollPage<B> {
    page: usize,
    bitmap: Arc<B>,
    image_count: usize,
    image_surface: usize,
}

/// A composited scroll viewport, reused while only the highlight changes.
struct ScrollView<B> {
    top: i64,
    bitmap: Arc<B>,
    image_count: usize,
    image_surface: usize,
}

/// Byte counts for what [`Document`] keeps resident between page renders.
///
/// Diagnostics only: `perf_probe` prints it so memory work can be measured
/// instead of guessed. It does not include the active chunk's Blitz DOM and
/// Parley layout, which the process RSS shows but this cannot enumerate.
#[derive(Debug, Clone, Default)]
pub struct MemoryBreakdown {
    /// Generated chunk HTML kept for relayouts (uncompressed size).
    pub source_bytes: usize,
    /// What the compressed chunk HTML actually holds.
    pub compressed_source_bytes: usize,
    /// Images replaced by a size placeholder (their pixels are painted from
    /// the original at draw time).
    pub placeheld_images: usize,
    pub chunk_count: usize,
    pub laid_out_chunks: usize,
    pub page_count: usize,
    /// Page metadata (start, clip, flow) of the laid-out chunks.
    pub page_meta_bytes: usize,
    /// One entry per laid-out line, used for page lookup.
    pub line_entries: usize,
    /// Page-start XPointers, the bulk of the page index strings.
    pub xpointer_bytes: usize,
    pub anchor_entries: usize,
    pub glyph_cache_bytes: usize,
    pub page_bitmap_bytes: usize,
    /// Line boxes of the chunk currently activated (freed on chunk change).
    pub active_line_boxes: usize,
    pub active_text_nodes: usize,
    /// Font files (mmapped; RSS counts only the pages touched).
    pub font_bytes: usize,
    /// Decompressed resources kept in the provider's LRU (images read to learn
    /// their size, CSS, spine documents).
    pub resource_cache_bytes: usize,
    /// Engine-generated resources pinned for the session (the SVG wrappers
    /// generated for image-only pages).
    pub pinned_bytes: usize,
    /// Page-sized PNGs of SVG resources.
    pub svg_cache_bytes: usize,
    /// The text the page map was built from.
    pub page_map_source_bytes: usize,
}

/// Absolute vertical extent of a replaced element (image) inside a chunk's
/// layout, so pagination can keep it on one page instead of clipping it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ContentBox {
    pub(crate) top: f32,
    pub(crate) bottom: f32,
}

#[derive(Clone)]
struct SnapshotLine {
    text: String,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    global_line: usize,
    /// The visual line the box belongs to; a formula's tokens share it.
    line_top: f32,
    math: bool,
}

pub struct Document {
    metadata: DocumentMetadata,
    width: u32,
    height: u32,
    layout_height: u32,
    page_margin: f32,
    margins: PageMargins,
    /// The device's memory limits, probed once at open. Chunk size, reserves,
    /// caches, the lazy-open threshold and the worker count all come from it;
    /// see `cre_book::memory`.
    memory: MemoryPolicy,
    font_css_size: f32,
    viewport_scale: f32,
    font_gamma: f32,
    /// How glyph outlines are hinted (`font.hinting.mode`). Paint-only: a
    /// change clears the page image cache but never relayouts.
    font_hinting: GlyphHinting,
    stylesheet: Option<String>,
    /// Family the reader picked inside the font file (a collection can hold
    /// several); `None` means "first family in the file".
    font_family: Option<String>,
    /// The blobs the current font context was built from. Kept (they are
    /// mmapped and shared) so a family change can rebuild the context without
    /// re-reading the files: two faces of a collection live in one file, so the
    /// path list alone does not say whether the context is stale.
    font_blobs: Vec<FontBlob>,
    embedded_styles_enabled: bool,
    /// Kept behind an `Arc` so the background layout worker can hold it while
    /// the reader keeps using the document.
    sources: Arc<[ChunkSource]>,
    /// Pre-paginated chunks and their own CSS viewport, parallel to `sources`.
    fixed_layouts: Vec<Option<FixedLayout>>,
    base_url: String,
    resources: ResourceSource,
    /// Page-size SVGs and the raster images replaced by a size placeholder.
    /// Painting reads the original pixels through `resources`.
    images: Arc<ImageRaster>,
    cover_image: Option<String>,
    has_non_linear_flows: bool,
    net: Arc<dyn NetProvider>,
    font_context: EngineFonts,
    /// Every chunk's own layout, parallel to `sources`.
    page_table: PageTable,
    /// Family names from the book's `@font-face` rules, in the order they are
    /// declared. The fonts themselves are loaded by Blitz (see
    /// `cre_book::font_faces_in` / `font_faces_in_stylesheets`); this is the
    /// list the reader shows.
    embedded_fonts: Vec<String>,
    /// Whether the book's own fonts may be used
    /// (`crengine.doc.embedded.fonts` in cre.cpp).
    ///
    /// Off strips the `@font-face` rules: from a chunk's HTML before it is
    /// parsed, and from the stylesheets `EpubNet`/`FileNet` serve (a chapter's
    /// `<link rel="stylesheet">` is fetched through them, so the rules are not
    /// in the chunk HTML at all). An atomic because the network provider holds
    /// the same flag and a relayout copies it into the background worker.
    embedded_fonts_flag: Arc<std::sync::atomic::AtomicBool>,
    /// The reader's font size, as `f32::to_bits`, shared with the net
    /// providers: a served stylesheet's absolute `font-size` keywords are
    /// turned into pixels against it, and a relayout updates it in place.
    css_font_size: Arc<std::sync::atomic::AtomicU32>,
    xpointer_pages: HashMap<String, usize>,
    href_pages: HashMap<(String, Option<String>), usize>,
    spine_to_chunk: HashMap<u32, usize>,
    /// Spine slot -> EPUB spine index. They differ when a spine item is split
    /// into several parts, which get their own slot so XPointers stay unique.
    spine_real_index: HashMap<u32, u32>,
    toc: Vec<TocEntry>,
    page_map_source: String,
    page_map: Vec<PageMapEntry>,
    /// Raw TOC/page-map items, kept until the layout can give them pages.
    raw_toc: Vec<RawTocItem>,
    raw_page_map_items: Vec<RawPageMapItem>,
    /// Where the book is in its layout pass (see [`LayoutPhase`]).
    phase: LayoutPhase,
    /// What the caller asked for: `Some(true)`/`Some(false)` force the lazy or
    /// the full open, `None` decides by book size. The decision is taken in
    /// [`Document::ensure_layout`], because the reader parses on `loadDocument`
    /// and lays out on `renderDocument` (see `cre-lua`). This is a policy
    /// input - which pass to choose - not the pass that is running: that is
    /// [`LayoutPhase`].
    lazy_open: Option<bool>,
    active: RefCell<Option<ActiveChunk>>,
    current_page: usize,
    background_color: u32,
    page_image_cache: RefCell<HashMap<usize, PageImage>>,
    page_cache_order: RefCell<Vec<usize>>,
    page_boxes_cache: RefCell<Option<(usize, Vec<SnapshotLine>)>>,
    /// `Some(top)` when the reader is in continuous scroll view.
    scroll_top: Option<i64>,
    /// Pages kept for compositing the scroll viewport (gray and color).
    scroll_gray_pages: RefCell<Vec<ScrollPage<PageBitmap>>>,
    scroll_color_pages: RefCell<Vec<ScrollPage<ColorPageBitmap>>>,
    /// Last composited viewport, before the selection highlight is applied.
    scroll_view_gray: RefCell<Option<ScrollView<PageBitmap>>>,
    scroll_view_color: RefCell<Option<ScrollView<ColorPageBitmap>>>,
    /// Glyph masks reused across page renders. Cleared when the font context
    /// changes, because the masks carry the face's outlines.
    paint_cache: RefCell<cre_paint::PaintCache>,
    /// Layouts installed by the background worker, so `cre-lua` can report a
    /// changed `getPartialRerenderingsCount()` to KOReader. A running total
    /// across passes, deliberately not part of [`LayoutPhase`]: the reader
    /// compares it with the value it saw last to notice that page numbers
    /// changed under it.
    background_installs: i64,
}

/// Where the book is in its layout pass.
///
/// The three states are exclusive, which is the point: this used to be
/// `layout_done: bool` plus `background: Option<BackgroundLayout>`, two fields
/// that could say "laid out and still starting" and left every reader to know
/// which combinations meant something. A book is either not laid out yet, or
/// has a complete page list, or is filling one in on a worker.
enum LayoutPhase {
    /// [`Document::ensure_layout`] has not run: there is no page list yet.
    Unstarted,
    /// Every chunk is laid out for the current settings.
    Complete,
    /// The opening chunk is laid out and a worker is filling in the rest, in
    /// reading order.
    Completing(BackgroundLayout),
}

impl LayoutPhase {
    /// True once a layout pass has started; the lazy/full choice is only
    /// available before that.
    fn started(&self) -> bool {
        !matches!(self, LayoutPhase::Unstarted)
    }

    /// Stops the worker, if one is running.
    ///
    /// A started pass ends up `Complete`; a book that has not been laid out yet
    /// stays `Unstarted`. The worker checks the cancel token before each chunk,
    /// so a pass that was replaced does not spend a chunk's layout on a page
    /// list nobody will see; dropping the receiver stops it right after the
    /// chunk in flight either way.
    fn stop(&mut self) {
        if let LayoutPhase::Completing(job) = self {
            job.cancel.store(1, std::sync::atomic::Ordering::SeqCst);
            *self = LayoutPhase::Complete;
        }
    }
}

/// A background layout job: one worker, laying chunks out in reading order.
///
/// Page numbers are cumulative, so the chunks must be done from the first one;
/// installing them in order keeps every page number exact as soon as its own
/// chunk is done. The worker builds its own Blitz documents (the DOM is not
/// `Send`), so the document it belongs to keeps its active chunk untouched.
struct BackgroundLayout {
    total: usize,
    done: usize,
    receiver: std::sync::mpsc::Receiver<(usize, ChunkLayout)>,
    /// Shared with the worker: set to non-zero by [`LayoutPhase::stop`], and
    /// checked before each chunk.
    cancel: Arc<std::sync::atomic::AtomicU64>,
}

impl Drop for Document {
    fn drop(&mut self) {
        // A detached worker would otherwise keep laying the book out after the
        // book was closed.
        self.stop_background_layout();
    }
}

mod style;
pub(crate) use crate::paint::image_boxes::placed_image_area;
pub(crate) use crate::paint::page_boxes::{page_for_node, page_for_spine_node};
pub(crate) use crate::paint::svg::*;
pub use crate::paint::svg::{render_svg_image, render_svg_image_fit};
pub(crate) use crate::reading::render::{render_length_to_i64, render_length_to_u64};
pub(crate) use dom::*;
pub(crate) use geometry::{StageTimer, collect_lines, paginate};
pub(crate) use style::*;
pub(crate) use support::hyperlinks::*;
pub(crate) use support::open::{detect_format, epub_cover_image, validate_options};
pub(crate) use support::process_memory::{resident_bytes, trim_memory};

pub(crate) use support::font_support::collect_font_datas;
pub use support::font_support::{FontBlob, load_font_blob, load_font_datas, resolve_font_paths};

//! Pagination: turn a chunk's line boxes and image boxes into page windows.
//!
//! This is the correctness core of "how a book is split into pages", so it is a
//! pure function over geometry: it takes no Blitz type and touches no document.
//! `cre-lib` maps its `LineBox`/`ContentBox` into [`LineSpan`]/[`BlockSpan`] at
//! the call site, which keeps the algorithm testable without a DOM (see the
//! property tests at the bottom: every line lands on exactly one page, pages do
//! not overflow, an image that fits is not split, and page order follows
//! document order).
//!
//! The output is a list of [`PageWindow`]s. A page has one origin (the y
//! subtracted for page-local coordinates) and two windows: the `own` window of
//! lines the page holds, and the `paint` window the rasteriser clips to. On a
//! text page the paint window starts at the first line's *ink* (so the page
//! above is not cut through a descender) while the own window starts at the
//! line's metric top (so the line is still selectable); the two are equal on
//! image and forced-break pages.
//!
//! The rules, in the order they are applied to one item (a line or an image):
//!
//! 1. A forced page break (`page-break-before`, a new spine item) starts a page
//!    when the page already has content; a break at the very start of a chunk
//!    would only add an empty page.
//! 2. A line that would run past the page bottom starts a new page — unless it
//!    is the first thing on the page (it would not fit anywhere).
//! 3. An image that does not fit starts a new page too, and if the page it is
//!    on has nothing but leading space, the page is re-anchored at the image
//!    instead (a full-page picture must not leave a blank page).
//! 4. A page with no text on it is empty, and the next text line starts at the
//!    current page rather than producing a page that holds nothing.

/// A line box, reduced to what pagination needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LineSpan {
    pub(crate) top: f32,
    /// Where the line's visual top is, which can be above `top` for a line with
    /// a decoration or a float; the page break keys off this.
    pub(crate) visual_top: f32,
    pub(crate) bottom: f32,
    /// Bottom of the line's own full-height box: its painted ink extended to
    /// the metric line height. Pagination compares this with the page bottom
    /// so a line's descender cannot be split off onto the next page. (The
    /// selection box's bottom is tiled onto the next line's ink instead, which
    /// would leave a page holding fewer lines than fit.)
    pub(crate) full_box_bottom: f32,
    /// Top of the line's painted ink; the selection box starts here. A text
    /// page starts here so the previous page is clipped below the last glyph's
    /// ink.
    pub(crate) ink_top: f32,
    /// Bottom of the line's painted ink. A descender can reach below the
    /// metric `bottom`; the page's paint window must still contain it.
    pub(crate) ink_bottom: f32,
    pub(crate) has_text: bool,
}

/// An image (or other content box) that must not be split across pages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BlockSpan {
    pub(crate) top: f32,
    pub(crate) bottom: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageGeometry {
    pub(crate) page_height: f32,
    pub(crate) margin_top: f32,
    pub(crate) margin_bottom: f32,
}

/// The one comparison slop every page-membership test uses.
///
/// It exists because line and box tops are rounded quantized coordinates: a
/// value a hair below a boundary still belongs to that boundary. Membership
/// itself lives in [`PageWindow::owns_top`]; nothing else may compare against
/// `own_top`/`own_bottom` with its own tolerance.
pub(crate) const PAGE_EPS: f32 = 0.5;

/// One page: where page-local coordinates start, the lines it owns, the window
/// text boxes use, and the band the rasteriser clips to.
///
/// Invariants `paginate` guarantees (asserted in the property tests):
///
/// - own windows are contiguous: `own_bottom[k] == own_top[k + 1]`, and the
///   last page ends at `origin + page_height - margin_bottom`;
/// - paint and clip windows are both contiguous the same way, so no pixel
///   belongs to two pages and none is dropped;
/// - `paint_top >= own_top`; a page that begins at an image or a forced break
///   has them equal;
/// - `clip_top >= own_top`, `clip_bottom >= clip_top`, and every text line a
///   page owns has its ink inside `[clip_top, clip_bottom]` where the next
///   page's first ink leaves room for it;
/// - every line is owned by exactly one page (`y + PAGE_EPS` decides, so a
///   line sitting exactly on a boundary belongs to the later page only).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageWindow {
    /// The y subtracted from document coordinates to get page-local ones.
    pub(crate) origin: f32,
    pub(crate) own_top: f32,
    pub(crate) own_bottom: f32,
    /// Window for text boxes and hit-testing: the page's content clipped to the
    /// lines it owns. It never grows to cover glyph ink outside the line box.
    pub(crate) paint_top: f32,
    pub(crate) paint_bottom: f32,
    /// Window the rasteriser clips to. It usually equals the paint window; at
    /// a boundary where the page above owns a descender, that page's
    /// `clip_bottom` grows down and this page's `clip_top` starts below its
    /// `paint_top`, so the ink is painted once.
    pub(crate) clip_top: f32,
    pub(crate) clip_bottom: f32,
}

impl PageWindow {
    /// Whether a line (or box) whose top is `y` belongs to this page.
    pub(crate) fn owns_top(&self, y: f32) -> bool {
        y + PAGE_EPS >= self.own_top && y + PAGE_EPS < self.own_bottom
    }

    /// Whether a line (or box) whose top is `y` starts on this page, i.e. the
    /// page above does not also reach it. Used to decide whether an element
    /// begins a page instead of spanning into it.
    pub(crate) fn starts_at(&self, y: f32) -> bool {
        y + PAGE_EPS >= self.own_top
    }

    /// The rasteriser's clip window in page-local coordinates.
    pub(crate) fn local_clip(&self) -> (f32, f32) {
        (self.clip_top - self.origin, self.clip_bottom - self.origin)
    }

    /// The single page of a fixed-layout chunk, which is never paginated:
    /// everything from the top of the page down to `height - margin_bottom`,
    /// matching the bottom `page_chunk_clip_bottom` used to compute for it.
    pub(crate) fn single_page(height: f32, margin_bottom: f32) -> Self {
        let bottom = height - margin_bottom;
        Self {
            origin: 0.0,
            own_top: 0.0,
            own_bottom: bottom,
            paint_top: 0.0,
            paint_bottom: bottom,
            clip_top: 0.0,
            clip_bottom: bottom,
        }
    }

    /// A zero stand-in for a page of a chunk that has not been laid out yet.
    pub(crate) fn stand_in() -> Self {
        Self::single_page(0.0, 0.0)
    }
}

/// 1-based page that owns `y` (in chunk coordinates), found by binary search.
///
/// `windows` must be sorted by `own_top` (pagination guarantees it). A `y`
/// above every page maps to the last page; one below the first to page 1.
pub(crate) fn page_containing(windows: &[PageWindow], y: f32) -> usize {
    windows.partition_point(|window| window.starts_at(y)).max(1)
}

/// Where a page starts while the walk is running: everything the start rule
/// fixes, without the ends, which are the next start's tops.
#[derive(Clone, Copy)]
struct StartDraft {
    origin: f32,
    own_top: f32,
    paint_top: f32,
}

impl StartDraft {
    fn window(self, own_bottom: f32, paint_bottom: f32) -> PageWindow {
        PageWindow {
            origin: self.origin,
            own_top: self.own_top,
            own_bottom,
            paint_top: self.paint_top,
            paint_bottom,
            clip_top: self.paint_top,
            clip_bottom: paint_bottom,
        }
    }
}

/// One item of the merged walk: a line or an image box, in document order.
enum Next {
    Line(usize),
    Block(usize),
}

/// Merges the two already-sorted item lists without building a third.
///
/// Lines arrive in document order (`sort_top`); `visual_top` matches it except
/// for MathML tokens, which are ordered by their formula's line. When that
/// leaves a line out of visual order - only possible inside a formula - an
/// index list sorted by `visual_top` is built instead.
struct Merger<'a> {
    lines: &'a [LineSpan],
    line_order: Option<Vec<u32>>,
    line_index: usize,
    blocks: &'a [BlockSpan],
    block_order: Option<Vec<u32>>,
    block_index: usize,
}

impl<'a> Merger<'a> {
    fn new(lines: &'a [LineSpan], blocks: &'a [BlockSpan]) -> Self {
        // The callers hand over sorted lists (lines in document order, boxes
        // by top). A list that came in unsorted still merges correctly; it
        // only costs an index vector, which the old sort of a combined item
        // list cost on every call.
        let line_order = sorted_order(lines, |line| line.visual_top);
        let block_order = sorted_order(blocks, |block| block.top);
        Self {
            lines,
            line_order,
            line_index: 0,
            blocks,
            block_order,
            block_index: 0,
        }
    }

    fn order_of(order: &Option<Vec<u32>>, index: usize) -> usize {
        match order {
            Some(order) => order[index] as usize,
            None => index,
        }
    }

    fn peek_line(&self) -> Option<f32> {
        if self.line_index >= self.lines.len() {
            return None;
        }
        let index = Self::order_of(&self.line_order, self.line_index);
        Some(self.lines[index].visual_top)
    }

    fn peek_block(&self) -> Option<f32> {
        if self.block_index >= self.blocks.len() {
            return None;
        }
        let index = Self::order_of(&self.block_order, self.block_index);
        Some(self.blocks[index].top)
    }

    fn next(&mut self) -> Option<Next> {
        // The old stable sort put lines before blocks at equal keys; `<=`
        // keeps that order.
        let take_line = match (self.peek_line(), self.peek_block()) {
            (Some(visual_top), Some(block_top)) => visual_top <= block_top,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => return None,
        };
        if take_line {
            let index = Self::order_of(&self.line_order, self.line_index);
            self.line_index += 1;
            Some(Next::Line(index))
        } else {
            let index = Self::order_of(&self.block_order, self.block_index);
            self.block_index += 1;
            Some(Next::Block(index))
        }
    }
}

/// `None` when `items` is already sorted by `key`, else the stable order of
/// its indices.
fn sorted_order<T>(items: &[T], key: impl Fn(&T) -> f32) -> Option<Vec<u32>> {
    if items.windows(2).all(|pair| key(&pair[0]) <= key(&pair[1])) {
        return None;
    }
    let mut order: Vec<u32> = (0..items.len() as u32).collect();
    order.sort_by(|&a, &b| key(&items[a as usize]).total_cmp(&key(&items[b as usize])));
    Some(order)
}

/// The kind of start that opens a page. `draft_for` is the single place that
/// turns a start rule into an origin/own/paint triple.
enum StartKind<'a> {
    /// The chunk's first page.
    First { first_top: f32 },
    /// A forced break consumed at a text line, opening at the break's own
    /// position when it is above the line (so a leading margin stays visible).
    Forced { at: Option<f32>, line: &'a LineSpan },
    /// A text line that does not fit starts a new page.
    LineOverflow {
        line: &'a LineSpan,
        previous_is_block: bool,
    },
    /// An image box that does not fit starts a new page.
    BlockOverflow { block: &'a BlockSpan },
    /// A forced break consumed at an image box: the page opens at the earlier
    /// of the break and the image.
    BlockForced { at: f32, block: &'a BlockSpan },
    /// The page so far holds only blank space above a picture; re-anchor it at
    /// the picture instead of adding an empty page.
    Reanchor { block: &'a BlockSpan },
}

fn draft_for(kind: StartKind, margin_top: f32) -> StartDraft {
    match kind {
        StartKind::First { first_top } => {
            // The first page starts at the top margin, but never below the
            // first line: documents whose content begins above the configured
            // top margin (e.g. a bare HTML file without the generator's body
            // padding) must not lose their opening line.
            let clip_top = if first_top.is_finite() {
                first_top.min(margin_top)
            } else {
                margin_top
            };
            StartDraft {
                origin: 0.0,
                own_top: clip_top,
                paint_top: clip_top,
            }
        }
        StartKind::Forced { at, line } => {
            let clip_top = at.unwrap_or(line.visual_top).min(line.visual_top);
            draft_at(clip_top, margin_top)
        }
        StartKind::LineOverflow {
            line,
            previous_is_block,
        } => page_start_for_line(line, margin_top, previous_is_block),
        StartKind::BlockOverflow { block } => draft_at(block.top, margin_top),
        StartKind::BlockForced { at, block } => draft_at(at.min(block.top), margin_top),
        StartKind::Reanchor { block } => StartDraft {
            origin: (block.top - margin_top).max(0.0),
            own_top: block.top,
            paint_top: block.top,
        },
    }
}

/// The walk that turns items into page starts.
///
/// The implicit state the rules need (page content, whether the page ends
/// with an image, and the forced break waiting for the first text line) lives
/// here instead of in raw locals, and every page start goes through `push`,
/// the only caller of `draft_for`.
struct Paginator<'a> {
    geometry: PageGeometry,
    page_content_height: f32,
    forced_breaks: &'a [f32],
    drafts: Vec<StartDraft>,
    forced_index: usize,
    /// A forced break seen before an empty line is deferred to the first line
    /// that carries text.
    pending_break: bool,
    pending_break_at: Option<f32>,
    /// Visible content on the current page: a line with text or an image box.
    /// A chunk starts on a fresh page, so a break before its very first
    /// content would only add an empty page.
    page_has_content: bool,
    /// The page's last content item was an image box, so the next page's clip
    /// stays at a metric top instead of a text ink top.
    page_ends_with_block: bool,
}

impl<'a> Paginator<'a> {
    fn new(geometry: PageGeometry, forced_breaks: &'a [f32], first_top: f32) -> Self {
        let page_content_height =
            (geometry.page_height - geometry.margin_top - geometry.margin_bottom).max(1.0);
        Self {
            geometry,
            page_content_height,
            forced_breaks,
            drafts: vec![draft_for(
                StartKind::First { first_top },
                geometry.margin_top,
            )],
            forced_index: 0,
            pending_break: false,
            pending_break_at: None,
            page_has_content: false,
            page_ends_with_block: false,
        }
    }

    fn push(&mut self, kind: StartKind<'_>) {
        let draft = draft_for(kind, self.geometry.margin_top);
        self.drafts.push(draft);
    }

    /// The page bottom the overflow rules compare against: the current page's
    /// own height, not the next page's window.
    fn current_clip_bottom(&self) -> f32 {
        let last = self.drafts.last().expect("a page is always open");
        last.origin + self.geometry.page_height - self.geometry.margin_bottom
    }

    fn current_own_top(&self) -> f32 {
        self.drafts.last().expect("a page is always open").own_top
    }

    fn on_block(&mut self, block: &BlockSpan) {
        // A spine item can start with an image instead of text (image-only
        // chapters, pre-paginated manga pages). Consume forced breaks before
        // deciding whether the image fits.
        while self.forced_index < self.forced_breaks.len()
            && self.forced_breaks[self.forced_index] <= block.top + PAGE_EPS
        {
            let forced = self.forced_breaks[self.forced_index];
            if forced > self.current_own_top() + PAGE_EPS
                && block.top > self.current_own_top() + PAGE_EPS
                && self.page_has_content
            {
                self.push(StartKind::BlockForced { at: forced, block });
                self.page_has_content = false;
            }
            self.forced_index += 1;
        }
        let current_own_top = self.current_own_top();
        if self.pending_break && self.page_has_content && block.top > current_own_top + PAGE_EPS {
            self.push(StartKind::BlockOverflow { block });
        }
        self.pending_break = false;
        let current_own_top = self.current_own_top();
        let clip_bottom = self.current_clip_bottom();
        let height = block.bottom - block.top;
        // Keep an image whole: start a new page when it does not fit in the
        // space left, unless it is taller than a page even on its own (then it
        // has to be clipped, which the CSS max-height prevents).
        if block.bottom > clip_bottom
            && block.top > current_own_top
            && height <= self.page_content_height
        {
            if self.page_has_content {
                self.push(StartKind::BlockOverflow { block });
            } else {
                // Only blank space (a leading margin or padding) is above the
                // picture, so moving it down would leave an empty page: start
                // this page at the picture instead, which is what a browser
                // does when a page begins with a full-page image.
                let draft = draft_for(StartKind::Reanchor { block }, self.geometry.margin_top);
                *self.drafts.last_mut().expect("a page is always open") = draft;
            }
        }
        self.page_has_content = true;
        self.page_ends_with_block = true;
    }

    fn on_line(&mut self, line: &LineSpan) {
        let current = self.current_own_top();
        while self.forced_index < self.forced_breaks.len()
            && self.forced_breaks[self.forced_index] <= line.visual_top + PAGE_EPS
        {
            let forced = self.forced_breaks[self.forced_index];
            if forced > current + PAGE_EPS && line.top > current + PAGE_EPS {
                self.pending_break = true;
                self.pending_break_at = Some(forced);
            }
            self.forced_index += 1;
        }

        // A page that only holds an empty line box is a blank page between two
        // chapters, and it cannot produce an XPointer. Wait for the first line
        // that carries text instead.
        if self.pending_break && line.has_text {
            self.pending_break = false;
            if self.page_has_content {
                let at = self.pending_break_at.take();
                self.push(StartKind::Forced { at, line });
                // The break already starts a page at this line; running the
                // height check as well pushed a second start for the same
                // line, which made an empty page and a duplicate start
                // XPointer.
                self.page_has_content = true;
                self.page_ends_with_block = false;
                return;
            }
        }

        let current = self.current_own_top();
        let clip_bottom = self.current_clip_bottom();
        // A decorated line's visual top can sit above its metric top, so
        // `line.top` alone is not enough to tell whether a new page would
        // begin later than this one; a start at the same position would leave
        // an empty page (and a duplicate start XPointer).
        if line.has_text
            && line.full_box_bottom > clip_bottom
            && line.visual_top > current + PAGE_EPS
        {
            let previous_is_block = self.page_ends_with_block;
            self.push(StartKind::LineOverflow {
                line,
                previous_is_block,
            });
            self.page_ends_with_block = false;
        }
        if line.has_text {
            self.page_has_content = true;
            self.page_ends_with_block = false;
        }
    }

    fn finish(self) -> Vec<PageWindow> {
        let PageGeometry {
            page_height,
            margin_bottom,
            ..
        } = self.geometry;
        // Fill in the ends: a page's windows end where the next page's begin;
        // the last page ends at its own bottom.
        let mut windows = Vec::with_capacity(self.drafts.len());
        for (index, draft) in self.drafts.iter().enumerate() {
            let page_bottom = draft.origin + page_height - margin_bottom;
            let (own_bottom, paint_bottom) = match self.drafts.get(index + 1) {
                Some(next) => (next.own_top, next.paint_top),
                None => (page_bottom, page_bottom),
            };
            windows.push(draft.window(own_bottom, paint_bottom));
        }
        windows
    }
}

pub(crate) fn paginate(
    lines: &[LineSpan],
    blocks: &[BlockSpan],
    forced_breaks: &[f32],
    geometry: PageGeometry,
) -> Vec<PageWindow> {
    let first_top = lines
        .first()
        .map(|line| line.visual_top)
        .into_iter()
        .chain(blocks.iter().map(|block| block.top))
        .fold(f32::INFINITY, f32::min);
    let mut paginator = Paginator::new(geometry, forced_breaks, first_top);
    let mut merger = Merger::new(lines, blocks);
    while let Some(next) = merger.next() {
        match next {
            Next::Line(index) => paginator.on_line(&lines[index]),
            Next::Block(index) => paginator.on_block(&blocks[index]),
        }
    }
    let mut windows = paginator.finish();
    keep_owned_ink_inside_clip(&mut windows, lines, blocks);
    windows
}

/// Grows each shared raster clip until the last text line the page above owns
/// keeps its descender.
///
/// A page that starts at a forced break or at a block begins at a *metric*
/// coordinate (the previous line's box bottom, an element's top). Glyph ink can
/// reach below that box bottom, and clip windows are contiguous, so clipping
/// there cut the descender off one page and painted the remainder at the top of
/// the next. Page ownership (`own_top`/`own_bottom`) and the text-box paint
/// window are deliberately left alone: only the clip the rasteriser uses moves.
///
/// The boundary stops at the next page's first painted ink or block top, so the
/// descender is not traded for a clipped ascender on the next page. A boundary
/// that cannot satisfy both (truly overlapping content) is left where it was.
fn keep_owned_ink_inside_clip(
    windows: &mut [PageWindow],
    lines: &[LineSpan],
    blocks: &[BlockSpan],
) {
    for index in 0..windows.len().saturating_sub(1) {
        let page = windows[index];
        let last_ink = lines
            .iter()
            .filter(|line| line.has_text && page.owns_top(line.top))
            .map(|line| line.ink_bottom)
            .fold(f32::NEG_INFINITY, f32::max);
        if !last_ink.is_finite() {
            continue;
        }
        let next = windows[index + 1];
        let next_line_ink = lines
            .iter()
            .filter(|line| line.has_text && next.owns_top(line.top))
            .map(|line| line.ink_top)
            .fold(f32::INFINITY, f32::min);
        let next_block_top = blocks
            .iter()
            .filter(|block| next.owns_top(block.top))
            .map(|block| block.top)
            .fold(f32::INFINITY, f32::min);
        let limit = next_line_ink.min(next_block_top);
        if !limit.is_finite() {
            continue;
        }
        let boundary = page.clip_bottom.max(last_ink).min(limit);
        if boundary > page.clip_bottom && boundary <= next.paint_bottom {
            windows[index].clip_bottom = boundary;
            windows[index + 1].clip_top = boundary;
        }
    }
}

/// A page start at a clip top that is also its own top (forced breaks, image
/// boxes): the page above ends exactly where the new one begins.
fn draft_at(clip_top: f32, margin_top: f32) -> StartDraft {
    StartDraft {
        origin: (clip_top - margin_top).max(0.0),
        own_top: clip_top,
        paint_top: clip_top,
    }
}

fn page_start_for_line(line: &LineSpan, margin_top: f32, previous_is_block: bool) -> StartDraft {
    // A page that starts at a text line is aligned by the line's *metric* top,
    // not by its ink: the ink gap depends on the glyphs of that one line
    // (capitals, ascenders, CJK), so anchoring the origin to it made the page
    // capacity and the first-line baseline move from page to page (7px across
    // jk.epub). The paint window still starts at the ink top on a text page,
    // so the page above is not clipped through a descender; image-only and
    // empty lines keep the metric top for their paint window too.
    let paint_top = if line.has_text && !previous_is_block {
        line.ink_top.max(line.visual_top)
    } else {
        line.visual_top
    };
    StartDraft {
        origin: (line.visual_top - margin_top).max(0.0),
        own_top: line.visual_top,
        paint_top,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A generated chunk: sorted, non-overlapping lines, image boxes between
    /// them, and forced breaks at some line tops.
    #[derive(Clone, Debug)]
    struct Document {
        lines: Vec<LineSpan>,
        blocks: Vec<BlockSpan>,
        breaks: Vec<f32>,
        geometry: PageGeometry,
    }

    #[derive(Clone, Debug)]
    struct GeneratedLine {
        /// 1 = a normal line (half the page content), 2 = an oversized line
        /// (taller than the page content).
        height_factor: i32,
        /// Ink starts this far below the metric top, as real fonts do;
        /// random per line because it is in reality.
        ink_gap: f32,
        /// A decoration (a rule, a float) can put the visual top above the
        /// metric top.
        decoration: f32,
        /// Extra distance to the next line beyond its ink.
        spacing: i32,
        has_text: bool,
    }

    fn generated_line() -> impl Strategy<Value = GeneratedLine> {
        (1i32..=2, 0.0f32..4.0, 0.0f32..3.0, 0..6i32, any::<bool>()).prop_map(
            |(height_factor, ink_gap, decoration, spacing, has_text)| GeneratedLine {
                height_factor,
                ink_gap,
                decoration,
                spacing,
                has_text,
            },
        )
    }

    fn document() -> impl Strategy<Value = Document> {
        (60u32..1600, 0u32..240, 0u32..240).prop_flat_map(
            |(page_height, margin_top, margin_bottom)| {
                let margin_top = margin_top.min(page_height / 8);
                let margin_bottom = margin_bottom.min(page_height / 8);
                let content = (page_height - margin_top - margin_bottom).max(1) as i32;
                let max_line = content.max(1);
                (
                    0..40usize,
                    prop::collection::vec(generated_line(), 0..40),
                    0..4usize,
                    0..40usize,
                )
                    .prop_map(
                        move |(blocks, generated, block_placements, breaks)| {
                            let mut lines = Vec::with_capacity(generated.len());
                            let mut top = 0.0f32;
                            for (index, line) in generated.iter().enumerate() {
                                let height = (max_line / line.height_factor) as f32;
                                lines.push(LineSpan {
                                    top,
                                    visual_top: top - line.decoration,
                                    bottom: top + height,
                                    full_box_bottom: top + height + line.ink_gap,
                                    ink_top: top + line.ink_gap,
                                    ink_bottom: top + height + line.ink_gap,
                                    has_text: line.has_text,
                                });
                                let next = generated.get(index + 1);
                                // Spacing absorbs both lines' ink so their inks
                                // do not overlap across the line boundary.
                                let spacing = next
                                    .map_or(line.spacing, |next| line.spacing.max(next.spacing));
                                top += height
                                    + line.ink_gap.max(next.map_or(0.0, |n| n.ink_gap))
                                    + spacing as f32;
                            }
                            let geometry = PageGeometry {
                                page_height: page_height as f32,
                                margin_top: margin_top as f32,
                                margin_bottom: margin_bottom as f32,
                            };
                            // An image sits at the top of one of the lines, or at
                            // the bottom of the last line when the chunk has no
                            // lines. Its height is usually under a page but can
                            // exceed one (a full-page plate).
                            let content_height = (geometry.page_height
                                - geometry.margin_top
                                - geometry.margin_bottom)
                                .max(1.0);
                            let mut block_spans = Vec::with_capacity(blocks);
                            for index in 0..blocks {
                                let at = lines
                                    .get(block_placements.wrapping_add(index) % lines.len().max(1))
                                    .map_or(0.0, |line| line.top);
                                let scale = if index % 5 == 4 { 1.3 } else { 0.6 };
                                let height = (content_height * scale).max(1.0);
                                block_spans.push(BlockSpan {
                                    top: at,
                                    bottom: at + height,
                                });
                            }
                            let mut break_points = Vec::with_capacity(breaks);
                            for index in 0..breaks.min(lines.len()) {
                                break_points.push(lines[index * 2 % lines.len()].visual_top);
                            }
                            break_points.sort_by(f32::total_cmp);
                            break_points.dedup();
                            Document {
                                lines,
                                blocks: block_spans,
                                breaks: break_points,
                                geometry,
                            }
                        },
                    )
            },
        )
    }

    fn window(
        origin: f32,
        own_top: f32,
        own_bottom: f32,
        paint_top: f32,
        paint_bottom: f32,
    ) -> PageWindow {
        PageWindow {
            origin,
            own_top,
            own_bottom,
            paint_top,
            paint_bottom,
            clip_top: paint_top,
            clip_bottom: paint_bottom,
        }
    }

    fn line(top: f32, height: f32) -> LineSpan {
        LineSpan {
            top,
            visual_top: top,
            bottom: top + height,
            full_box_bottom: top + height,
            ink_top: top,
            ink_bottom: top + height,
            has_text: true,
        }
    }

    /// The page windows these inputs produced before the page-window refactor.
    /// A change here is a change in how books are paginated, and needs its own
    /// reason - the property tests only say the result is self-consistent.
    #[test]
    fn page_windows_are_unchanged() {
        let geometry = PageGeometry {
            page_height: 100.0,
            margin_top: 10.0,
            margin_bottom: 10.0,
        };
        let lines: Vec<LineSpan> = (0..10)
            .map(|index| line(index as f32 * 20.0, 20.0))
            .collect();

        // Ten 20px lines on a 100px page with 10px margins: two pages of four
        // lines each (80..160, then 160..180), starting at their line tops.
        assert_eq!(
            paginate(&lines, &[], &[], geometry),
            vec![
                window(0.0, 0.0, 80.0, 0.0, 80.0),
                window(70.0, 80.0, 160.0, 80.0, 160.0),
                window(150.0, 160.0, 240.0, 160.0, 240.0),
            ]
        );

        // A forced break before the sixth line starts a page at the break
        // (100), and the remaining lines still break at the page bottom after
        // it.
        assert_eq!(
            paginate(&lines, &[], &[100.0], geometry),
            vec![
                window(0.0, 0.0, 80.0, 0.0, 80.0),
                window(70.0, 80.0, 100.0, 80.0, 100.0),
                window(90.0, 100.0, 180.0, 100.0, 180.0),
                window(170.0, 180.0, 260.0, 180.0, 260.0),
            ]
        );

        // A 60px image at 80..140 fits the page that starts at 80 (its content
        // window ends at 160), so it does not move anything.
        let blocks = [BlockSpan {
            top: 80.0,
            bottom: 140.0,
        }];
        assert_eq!(
            paginate(&lines, &blocks, &[], geometry),
            vec![
                window(0.0, 0.0, 80.0, 0.0, 80.0),
                window(70.0, 80.0, 160.0, 80.0, 160.0),
                window(150.0, 160.0, 240.0, 160.0, 240.0),
            ]
        );

        // An image that is the chunk's first content anchors the first page to
        // its top (4), so the leading margin does not become a blank page.
        let lines: Vec<LineSpan> = (0..3)
            .map(|index| line(80.0 + index as f32 * 20.0, 20.0))
            .collect();
        let blocks = [BlockSpan {
            top: 4.0,
            bottom: 64.0,
        }];
        assert_eq!(
            paginate(&lines, &blocks, &[], geometry),
            vec![
                window(0.0, 4.0, 80.0, 4.0, 80.0),
                window(70.0, 80.0, 160.0, 80.0, 160.0),
            ]
        );
    }

    /// A forced break (a new spine section) starts at the previous line's
    /// metric bottom. A descender can reach below it; the page above must keep
    /// those pixels instead of having them painted at the top of the next page.
    #[test]
    fn a_forced_break_keeps_the_previous_lines_descender() {
        let geometry = PageGeometry {
            page_height: 100.0,
            margin_top: 10.0,
            margin_bottom: 10.0,
        };
        let lines = vec![
            LineSpan {
                top: 0.0,
                visual_top: 0.0,
                bottom: 20.0,
                full_box_bottom: 20.0,
                ink_top: 0.0,
                ink_bottom: 20.0,
                has_text: true,
            },
            LineSpan {
                top: 20.0,
                visual_top: 20.0,
                bottom: 40.0,
                full_box_bottom: 46.0,
                ink_top: 20.0,
                ink_bottom: 46.0,
                has_text: true,
            },
            // The next section opens with an empty line box; it paints
            // nothing, so it must not limit the boundary.
            LineSpan {
                top: 40.0,
                visual_top: 40.0,
                bottom: 46.0,
                full_box_bottom: 46.0,
                ink_top: 40.0,
                ink_bottom: 46.0,
                has_text: false,
            },
            LineSpan {
                top: 46.0,
                visual_top: 46.0,
                bottom: 66.0,
                full_box_bottom: 66.0,
                ink_top: 52.0,
                ink_bottom: 66.0,
                has_text: true,
            },
        ];
        let windows = paginate(&lines, &[], &[40.0], geometry);
        assert_eq!(windows.len(), 2);
        assert_eq!(
            windows[1].own_top, 40.0,
            "ownership still follows the metric line top"
        );
        assert_eq!(
            windows[0].paint_bottom, 40.0,
            "text boxes still end at the forced break"
        );
        assert_eq!(
            windows[0].clip_bottom, 46.0,
            "the descender must stay on the page that owns the line"
        );
        assert_eq!(
            windows[1].clip_top, windows[0].clip_bottom,
            "clip windows must stay contiguous"
        );
        assert!(windows[1].clip_top <= lines[3].ink_top);
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 200, ..ProptestConfig::default() })]

        /// The window invariants and page membership: every line lands on
        /// exactly one page, the assignment follows document order, and no
        /// line is painted outside its page.
        #[test]
        fn every_line_lands_on_one_page_and_pages_do_not_overflow(doc in document()) {
            let windows = paginate(&doc.lines, &doc.blocks, &doc.breaks, doc.geometry);
            prop_assert!(!windows.is_empty());
            // Starts move forward, own windows and paint windows meet exactly.
            for pair in windows.windows(2) {
                prop_assert!(pair[1].paint_top > pair[0].paint_top + 0.4,
                    "pages must start strictly later: {:?}", windows);
                prop_assert!(pair[1].own_top > pair[0].own_top + 0.4,
                    "page own windows must start strictly later: {:?}", windows);
                prop_assert!((pair[0].own_bottom - pair[1].own_top).abs() < 1e-4,
                    "own windows must meet: {:?}", windows);
                prop_assert!((pair[0].paint_bottom - pair[1].paint_top).abs() < 1e-4,
                    "paint windows must meet: {:?}", windows);
                prop_assert!((pair[0].clip_bottom - pair[1].clip_top).abs() < 1e-4,
                    "clip windows must meet: {:?}", windows);
            }
            for w in &windows {
                prop_assert!(w.paint_top >= w.own_top,
                    "a page cannot paint above its own window: {:?}", windows);
                prop_assert!(w.clip_top >= w.own_top,
                    "a page cannot clip above its own window: {:?}", windows);
                prop_assert!(w.clip_bottom >= w.clip_top,
                    "clip window must not invert: {:?}", windows);
                prop_assert!(w.own_bottom >= w.own_top,
                    "own window must not invert: {:?}", windows);
            }

            let page_height = doc.geometry.page_height;
            let margin_bottom = doc.geometry.margin_bottom;
            let mut previous = 0usize;
            // The last page is open below its bottom: a line that never
            // breaks (a text-less line box past the page bottom) still
            // belongs to it, the same way `page_containing` resolves it.
            let owner_of = |y: f32| {
                windows.iter().enumerate().find(|(index, window)| {
                    window.owns_top(y)
                        || (*index + 1 == windows.len() && window.starts_at(y))
                })
            };
            // The first line with text on each page is exempt from the fit
            // checks: it is the one pagination cannot move any further down
            // (a forced break with a large leading margin can leave it taller
            // than the space that remains).
            let mut first_top: Vec<Option<f32>> = vec![None; windows.len()];
            for line in doc.lines.iter().filter(|line| line.has_text) {
                if let Some((page, _)) = owner_of(line.top) {
                    let slot = &mut first_top[page];
                    *slot = Some(slot.map_or(line.top, |top| top.min(line.top)));
                }
            }
            for (index, line) in doc.lines.iter().enumerate() {
                let owners: Vec<usize> = windows
                    .iter()
                    .enumerate()
                    .filter(|(page_index, window)| {
                        window.owns_top(line.top)
                            || (*page_index + 1 == windows.len() && window.starts_at(line.top))
                    })
                    .map(|(page, _)| page)
                    .collect();
                // A text-less spacing box can sit outside every window: above
                // a page re-anchored at its first picture, or past the last
                // page's bottom. It paints nothing, so that is harmless.
                if owners.is_empty() {
                    prop_assert!(
                        !line.has_text,
                        "text line {} at {} belongs to no page: {:?}",
                        index, line.top, windows
                    );
                    continue;
                }
                prop_assert_eq!(
                    owners.len(), 1,
                    "line {} at {} must belong to exactly one page: {:?}",
                    index, line.top, windows
                );
                let page = owners[0];
                prop_assert!(page >= previous, "page order must follow document order");
                previous = page;
                // A line fits in its page unless it is the page's first line
                // and taller than the page content (a single oversized line).
                let page_bottom = windows[page].origin + page_height - margin_bottom;
                let first_on_page =
                    first_top[page].is_some_and(|top| (line.top - top).abs() < 1e-3);
                // A text-less line box is spacing only: pagination never
                // moves it by itself, and it paints nothing, so it may reach
                // past the page bottom.
                prop_assert!(
                    line.bottom <= page_bottom + PAGE_EPS || first_on_page || !line.has_text,
                    "line {} at {}-{} spills past page {} (bottom {}): {:?}",
                    index, line.top, line.bottom, page, page_bottom, windows
                );
                // A line's full box (descender included) stays inside the
                // page's geometric bottom unless it is the page's first line.
                // The *paint* window can end above that when the next page
                // starts with a decorated line whose visual top reaches back
                // into this line (D2 in the plan: the current clipping is
                // kept, so that overlap is not asserted here).
                prop_assert!(
                    line.full_box_bottom <= page_bottom + PAGE_EPS
                        || first_on_page
                        || !line.has_text,
                    "line {} at {}-{} paints past page {} (bottom {}): {:?}",
                    index, line.top, line.full_box_bottom, page, page_bottom, windows
                );
            }
        }

        /// An image that fits in a page is never cut by a page break.
        #[test]
        fn a_fitting_image_is_not_split(doc in document()) {
            let windows = paginate(&doc.lines, &doc.blocks, &doc.breaks, doc.geometry);
            let page_height = doc.geometry.page_height;
            let margin_bottom = doc.geometry.margin_bottom;
            let content_height =
                (page_height - doc.geometry.margin_top - margin_bottom).max(1.0);
            for (index, block) in doc.blocks.iter().enumerate() {
                let height = block.bottom - block.top;
                if height > content_height {
                    continue;
                }
                let page = windows.iter().enumerate().position(|(page_index, w)| {
                    w.owns_top(block.top)
                        || (page_index + 1 == windows.len() && w.starts_at(block.top))
                });
                prop_assert!(page.is_some(), "image {} is on no page: {:?}", index, windows);
                let page = page.unwrap();
                let at_page_top = block.top - windows[page].own_top < PAGE_EPS;
                let page_bottom = windows[page].origin + page_height - margin_bottom;
                prop_assert!(
                    block.bottom <= page_bottom + PAGE_EPS || at_page_top,
                    "image {} at {}-{} is split across page {} (bottom {}): {:?}",
                    index, block.top, block.bottom, page, page_bottom, windows
                );
            }
        }
    }
}

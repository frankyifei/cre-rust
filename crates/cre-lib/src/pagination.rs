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
    /// Bottom of the same full-height box the selection UI uses: the line's
    /// painted ink extended to the metric line height. Pagination compares
    /// this with the page bottom so a line's descender cannot be split off
    /// onto the next page.
    pub(crate) full_box_bottom: f32,
    /// Top of the shared selection box. A text page starts here so the
    /// previous page is clipped below the last glyph's ink.
    pub(crate) ink_top: f32,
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

/// One page: where page-local coordinates start, the lines it owns, and the
/// band it paints.
///
/// Invariants `paginate` guarantees (asserted in the property tests):
///
/// - own windows are contiguous: `own_bottom[k] == own_top[k + 1]`, and the
///   last page ends at `origin + page_height - margin_bottom`;
/// - paint windows are contiguous the same way, so no pixel belongs to two
///   pages and none is dropped;
/// - `paint_top >= own_top`; a page that begins at an image or a forced break
///   has them equal;
/// - every line is owned by exactly one page (`y + PAGE_EPS` decides, so a
///   line sitting exactly on a boundary belongs to the later page only).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageWindow {
    /// The y subtracted from document coordinates to get page-local ones.
    pub(crate) origin: f32,
    pub(crate) own_top: f32,
    pub(crate) own_bottom: f32,
    pub(crate) paint_top: f32,
    pub(crate) paint_bottom: f32,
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

    /// The paint window in page-local coordinates.
    pub(crate) fn local_paint(&self) -> (f32, f32) {
        (
            self.paint_top - self.origin,
            self.paint_bottom - self.origin,
        )
    }

    /// The single page of a fixed-layout chunk, which is never paginated.
    pub(crate) fn single_page(height: f32) -> Self {
        Self {
            origin: 0.0,
            own_top: 0.0,
            own_bottom: height,
            paint_top: 0.0,
            paint_bottom: height,
        }
    }

    /// A zero stand-in for a page of a chunk that has not been laid out yet.
    pub(crate) fn stand_in() -> Self {
        Self::single_page(0.0)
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
        }
    }
}

pub(crate) fn paginate(
    lines: &[LineSpan],
    blocks: &[BlockSpan],
    forced_breaks: &[f32],
    geometry: PageGeometry,
) -> Vec<PageWindow> {
    let PageGeometry {
        page_height,
        margin_top,
        margin_bottom,
    } = geometry;

    // The first page starts at the top margin, but never below the first
    // line: documents whose content begins above the configured top margin
    // (e.g. a bare HTML file without the generator's body padding) must not
    // lose their opening line.
    let first_top = lines
        .first()
        .map(|line| line.visual_top)
        .into_iter()
        .chain(blocks.first().map(|block| block.top))
        .fold(f32::INFINITY, f32::min);
    let first_clip_top = if first_top.is_finite() {
        first_top.min(margin_top)
    } else {
        margin_top
    };
    let page_content_height = (page_height - margin_top - margin_bottom).max(1.0);
    let mut drafts = vec![StartDraft {
        origin: 0.0,
        own_top: first_clip_top,
        paint_top: first_clip_top,
    }];
    let mut forced_index = 0usize;
    let mut pending_break = false;
    // Where the pending forced break starts the page. It is the element's own
    // top, not the first line's: a section that opens with a top margin (a
    // chapter title pushed 40% down, say) keeps that margin on the new page
    // instead of having it trimmed away.
    let mut pending_break_at: Option<f32> = None;
    // Visible content on the current page: a line with text or an image box.
    // A chunk starts on a fresh page, so a break before its very first content
    // would only add an empty page.
    let mut page_has_content = false;
    // Whether the last content item placed on the current page was an image
    // block. A page ending in an image must keep its metric bottom: moving the
    // next page's clip to a text ink top would cut the image's lower edge.
    let mut page_ends_with_block = false;

    // Walk lines and image boxes together, in document order.
    let mut items: Vec<(f32, Option<usize>, Option<usize>)> =
        Vec::with_capacity(lines.len() + blocks.len());
    for (index, line) in lines.iter().enumerate() {
        items.push((line.visual_top, Some(index), None));
    }
    for (index, block) in blocks.iter().enumerate() {
        items.push((block.top, None, Some(index)));
    }
    items.sort_by(|left, right| left.0.total_cmp(&right.0));

    for (_, line_slot, block_slot) in items {
        if let Some(block_index) = block_slot {
            let block = &blocks[block_index];
            // A spine item can start with an image instead of text (image-only
            // chapters, pre-paginated manga pages). Consume forced breaks
            // before deciding whether the image fits.
            while forced_index < forced_breaks.len()
                && forced_breaks[forced_index] <= block.top + PAGE_EPS
            {
                if forced_breaks[forced_index] > drafts.last().unwrap().own_top + PAGE_EPS
                    && block.top > drafts.last().unwrap().own_top + PAGE_EPS
                    && page_has_content
                {
                    let clip_top = forced_breaks[forced_index].min(block.top);
                    drafts.push(draft_at(clip_top, margin_top));
                    page_has_content = false;
                }
                forced_index += 1;
            }
            let current_own_top = drafts.last().unwrap().own_top;
            if pending_break && page_has_content && block.top > current_own_top + PAGE_EPS {
                drafts.push(draft_at(block.top, margin_top));
            }
            pending_break = false;
            let current_own_top = drafts.last().unwrap().own_top;
            let clip_bottom = drafts.last().unwrap().origin + page_height - margin_bottom;
            let height = block.bottom - block.top;
            // Keep an image whole: start a new page when it does not fit in
            // the space left, unless it is taller than a page even on its own
            // (then it has to be clipped, which the CSS max-height prevents).
            if block.bottom > clip_bottom
                && block.top > current_own_top
                && height <= page_content_height
            {
                if page_has_content {
                    drafts.push(draft_at(block.top, margin_top));
                } else {
                    // Only blank space (a leading margin or padding) is above
                    // the picture, so moving it down would leave an empty page:
                    // start this page at the picture instead, which is what a
                    // browser does when a page begins with a full-page image.
                    let draft = drafts.last_mut().unwrap();
                    draft.paint_top = block.top;
                    draft.own_top = block.top;
                    draft.origin = (block.top - margin_top).max(0.0);
                }
            }
            page_has_content = true;
            page_ends_with_block = true;
            continue;
        }
        let Some(line_index) = line_slot else {
            continue;
        };
        let line = &lines[line_index];
        let current = drafts.last().unwrap();
        while forced_index < forced_breaks.len()
            && forced_breaks[forced_index] <= line.visual_top + PAGE_EPS
        {
            if forced_breaks[forced_index] > current.own_top + PAGE_EPS
                && line.top > current.own_top + PAGE_EPS
            {
                pending_break = true;
                pending_break_at = Some(forced_breaks[forced_index]);
            }
            forced_index += 1;
        }

        // A page that only holds an empty line box is a blank page between two
        // chapters, and it cannot produce an XPointer. Wait for the first line
        // that carries text instead.
        if pending_break && line.has_text {
            pending_break = false;
            if page_has_content {
                drafts.push(page_start_for_break(
                    line,
                    pending_break_at.take(),
                    margin_top,
                ));
                // The break already starts a page at this line; running the
                // height check as well pushed a second start for the same line,
                // which made an empty page and a duplicate start XPointer.
                page_has_content = true;
                page_ends_with_block = false;
                continue;
            }
        }

        let current = drafts.last().unwrap();
        let clip_bottom = current.origin + page_height - margin_bottom;
        // A decorated line's visual top can sit above its metric top, so
        // `line.top` alone is not enough to tell whether a new page would
        // begin later than this one; a start at the same position would leave
        // an empty page (and a duplicate start XPointer).
        if line.has_text
            && line.full_box_bottom > clip_bottom
            && line.visual_top > current.own_top + PAGE_EPS
        {
            drafts.push(page_start_for_line(line, margin_top, page_ends_with_block));
            page_ends_with_block = false;
        }
        if line.has_text {
            page_has_content = true;
            page_ends_with_block = false;
        }
    }

    // Fill in the ends: a page's windows end where the next page's begin; the
    // last page ends at its own bottom.
    let mut windows = Vec::with_capacity(drafts.len());
    for (index, draft) in drafts.iter().enumerate() {
        let page_bottom = draft.origin + page_height - margin_bottom;
        let (own_bottom, paint_bottom) = match drafts.get(index + 1) {
            Some(next) => (next.own_top, next.paint_top),
            None => (page_bottom, page_bottom),
        };
        windows.push(draft.window(own_bottom, paint_bottom));
    }
    windows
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

/// Page start for a forced break: the break's own position when it is above
/// the line (so a leading margin stays visible), never below the line.
fn page_start_for_break(line: &LineSpan, at: Option<f32>, margin_top: f32) -> StartDraft {
    let clip_top = at.unwrap_or(line.visual_top).min(line.visual_top);
    draft_at(clip_top, margin_top)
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
        }
    }

    fn line(top: f32, height: f32) -> LineSpan {
        LineSpan {
            top,
            visual_top: top,
            bottom: top + height,
            full_box_bottom: top + height,
            ink_top: top,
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
            }
            for w in &windows {
                prop_assert!(w.paint_top >= w.own_top,
                    "a page cannot paint above its own window: {:?}", windows);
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

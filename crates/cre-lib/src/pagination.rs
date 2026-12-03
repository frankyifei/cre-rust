//! Pagination: turn a chunk's line boxes and image boxes into page starts.
//!
//! This is the correctness core of "how a book is split into pages", so it is a
//! pure function over geometry: it takes no Blitz type and touches no document.
//! `cre-lib` maps its `LineBox`/`ContentBox` into [`LineSpan`]/[`BlockSpan`] at
//! the call site, which keeps the algorithm testable without a DOM (see the
//! property tests at the bottom: every line lands on exactly one page, pages do
//! not overflow, an image that fits is not split, and page order follows
//! document order).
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

/// Where a page starts: `top` is what is subtracted from a y coordinate to get
/// a page-local one, `clip_top` is where the page's content window begins.
///
/// `clip_top` can sit below `content_top`: a text page is painted and clipped
/// from the first line's ink top (`clip_top`), while the line still belongs to
/// that page from its metric top (`content_top`). Page membership tests (which
/// line lands on which page, which box a hit test finds) must use
/// `content_top`: a line's ink starts below its own top, so testing `line.top`
/// against `clip_top` dropped every page's first line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageStart {
    pub(crate) top: f32,
    pub(crate) clip_top: f32,
    pub(crate) content_top: f32,
}

/// Slop for float comparisons when deciding whether a break is at the current
/// page start or inside it.
const BREAK_EPSILON: f32 = 0.5;

pub(crate) fn paginate(
    lines: &[LineSpan],
    blocks: &[BlockSpan],
    forced_breaks: &[f32],
    geometry: PageGeometry,
) -> Vec<PageStart> {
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
    let mut starts = vec![PageStart {
        top: 0.0,
        clip_top: first_clip_top,
        content_top: first_clip_top,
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
            // chapters, pre-paginated manga pages). Forced page breaks were
            // only consumed in the text-line branch, so the break at such a
            // section was ignored and two spine items shared a page. Consume
            // the break here too, before deciding whether the image fits.
            while forced_index < forced_breaks.len()
                && forced_breaks[forced_index] <= block.top + BREAK_EPSILON
            {
                if forced_breaks[forced_index] > starts.last().unwrap().content_top + BREAK_EPSILON
                    && block.top > starts.last().unwrap().content_top + BREAK_EPSILON
                    && page_has_content
                {
                    let clip_top = forced_breaks[forced_index].min(block.top);
                    starts.push(PageStart {
                        top: (clip_top - margin_top).max(0.0),
                        clip_top,
                        content_top: clip_top,
                    });
                    page_has_content = false;
                }
                forced_index += 1;
            }
            let current_content_top = starts.last().unwrap().content_top;
            if pending_break && page_has_content && block.top > current_content_top + BREAK_EPSILON
            {
                starts.push(PageStart {
                    top: (block.top - margin_top).max(0.0),
                    clip_top: block.top,
                    content_top: block.top,
                });
            }
            pending_break = false;
            let current_content_top = starts.last().unwrap().content_top;
            let clip_bottom = starts.last().unwrap().top + page_height - margin_bottom;
            let height = block.bottom - block.top;
            // Keep an image whole: start a new page when it does not fit in
            // the space left, unless it is taller than a page even on its own
            // (then it has to be clipped, which the CSS max-height prevents).
            if block.bottom > clip_bottom
                && block.top > current_content_top
                && height <= page_content_height
            {
                if page_has_content {
                    starts.push(PageStart {
                        top: (block.top - margin_top).max(0.0),
                        clip_top: block.top,
                        content_top: block.top,
                    });
                } else {
                    // Only blank space (a leading margin or padding) is above
                    // the picture, so moving it down would leave an empty page:
                    // start this page at the picture instead, which is what a
                    // browser does when a page begins with a full-page image.
                    let start = starts.last_mut().unwrap();
                    start.clip_top = block.top;
                    start.content_top = block.top;
                    start.top = (block.top - margin_top).max(0.0);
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
        let current = starts.last().unwrap();
        while forced_index < forced_breaks.len()
            && forced_breaks[forced_index] <= line.visual_top + BREAK_EPSILON
        {
            if forced_breaks[forced_index] > current.content_top + BREAK_EPSILON
                && line.top > current.content_top + BREAK_EPSILON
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
                starts.push(page_start_for_break(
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

        let current = starts.last().unwrap();
        let clip_bottom = current.top + page_height - margin_bottom;
        if line.has_text && line.full_box_bottom > clip_bottom && line.top > current.content_top {
            starts.push(page_start_for_line(line, margin_top, page_ends_with_block));
            page_ends_with_block = false;
        }
        if line.has_text {
            page_has_content = true;
            page_ends_with_block = false;
        }
    }
    starts
}

/// Page start for a forced break: the break's own position when it is above
/// the line (so a leading margin stays visible), never below the line.
fn page_start_for_break(line: &LineSpan, at: Option<f32>, margin_top: f32) -> PageStart {
    let clip_top = at.unwrap_or(line.visual_top).min(line.visual_top);
    PageStart {
        top: (clip_top - margin_top).max(0.0),
        clip_top,
        content_top: clip_top,
    }
}

fn page_start_for_line(line: &LineSpan, margin_top: f32, previous_is_block: bool) -> PageStart {
    // Text lines start at their ink top so a page above is not clipped through
    // a descender. Image-only and empty lines keep the metric top: moving
    // their clip would cut a full-page image that pagination kept whole.
    let clip_top = if line.has_text && !previous_is_block {
        line.ink_top.max(line.visual_top)
    } else {
        line.visual_top
    };
    let top = (clip_top - margin_top).max(0.0);
    PageStart {
        top,
        clip_top,
        content_top: line.visual_top,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A generated chunk: sorted, non-overlapping lines, image boxes between
    /// them, and forced breaks at some line tops.
    /// How far a generated line's ink starts below its metric top, as real
    /// fonts do. Keeps the property tests honest about the clip/membership
    /// split.
    const INK_GAP: f32 = 2.0;

    #[derive(Clone, Debug)]
    struct Document {
        lines: Vec<LineSpan>,
        blocks: Vec<BlockSpan>,
        breaks: Vec<f32>,
        geometry: PageGeometry,
    }

    fn document() -> impl Strategy<Value = Document> {
        (60u32..1600, 0u32..240, 0u32..240).prop_flat_map(
            |(page_height, margin_top, margin_bottom)| {
                let margin_top = margin_top.min(page_height / 8);
                let margin_bottom = margin_bottom.min(page_height / 8);
                let content = (page_height - margin_top - margin_bottom).max(1) as i32;
                let max_line = (content * 3 / 4).max(1);
                (
                    0..40usize,
                    prop::collection::vec(1i32..=max_line, 0..40),
                    0..4usize,
                    0..40usize,
                    0..8i32,
                )
                    .prop_map(
                        move |(blocks, heights, block_placements, breaks, gap)| {
                            let gap = gap as f32;
                            let mut lines = Vec::with_capacity(heights.len());
                            let mut top = 0.0f32;
                            for height in heights {
                                let height = height as f32;
                                lines.push(LineSpan {
                                    top,
                                    visual_top: top,
                                    bottom: top + height,
                                    full_box_bottom: top + height + INK_GAP,
                                    ink_top: top + INK_GAP,
                                    has_text: true,
                                });
                                top += height + gap;
                            }
                            let geometry = PageGeometry {
                                page_height: page_height as f32,
                                margin_top: margin_top as f32,
                                margin_bottom: margin_bottom as f32,
                            };
                            // An image sits at the top of one of the lines, or at the
                            // bottom of the last line when the chunk has no lines.
                            let content_height = (geometry.page_height
                                - geometry.margin_top
                                - geometry.margin_bottom)
                                .max(1.0);
                            let mut block_spans = Vec::with_capacity(blocks);
                            for index in 0..blocks {
                                let at = lines
                                    .get(block_placements.wrapping_add(index) % lines.len().max(1))
                                    .map_or(0.0, |line| line.top);
                                let height = (content_height * 0.6).max(1.0);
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

    /// The window a page owns: from its `content_top` to the next page's, with
    /// the last page open-ended. Within a page, content is clipped at the
    /// page's own bottom.
    fn windows(starts: &[PageStart], page_height: f32, margin_bottom: f32) -> Vec<(f32, f32, f32)> {
        starts
            .iter()
            .enumerate()
            .map(|(index, start)| {
                let lower = start.content_top;
                let upper = starts
                    .get(index + 1)
                    .map_or(f32::INFINITY, |next| next.content_top);
                let content_bottom = start.top + page_height - margin_bottom;
                (lower, upper, content_bottom)
            })
            .collect()
    }

    fn page_of(top: f32, windows: &[(f32, f32, f32)]) -> Option<usize> {
        windows
            .iter()
            .position(|(lower, upper, _)| top >= *lower - 0.001 && top < *upper)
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

    fn start(top: f32, clip_top: f32) -> PageStart {
        PageStart {
            top,
            clip_top,
            content_top: clip_top,
        }
    }

    /// The page starts these inputs produced before the module split. A change
    /// here is a change in how books are paginated, and needs its own reason -
    /// the property tests only say the result is self-consistent.
    #[test]
    fn page_starts_are_unchanged() {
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
            vec![start(0.0, 0.0), start(70.0, 80.0), start(150.0, 160.0),]
        );

        // A forced break before the sixth line starts a page at the break (100),
        // and the remaining lines still break at the page bottom after it.
        assert_eq!(
            paginate(&lines, &[], &[100.0], geometry),
            vec![
                start(0.0, 0.0),
                start(70.0, 80.0),
                start(90.0, 100.0),
                start(170.0, 180.0),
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
            vec![start(0.0, 0.0), start(70.0, 80.0), start(150.0, 160.0),]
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
            vec![start(0.0, 4.0), start(70.0, 80.0)]
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 200, ..ProptestConfig::default() })]

        /// Every line lands on exactly one page, the assignment follows document
        /// order, and no page is taller than the page it has.
        #[test]
        fn every_line_lands_on_one_page_and_pages_do_not_overflow(doc in document()) {
            let starts = paginate(&doc.lines, &doc.blocks, &doc.breaks, doc.geometry);
            prop_assert!(!starts.is_empty());
            // Starts move forward; a page that started at the same place would
            // be a duplicate (and a duplicate XPointer).
            for pair in starts.windows(2) {
                prop_assert!(pair[1].clip_top > pair[0].clip_top + 0.4,
                    "pages must start strictly later: {:?}", starts);
                prop_assert!(pair[1].content_top > pair[0].content_top + 0.4,
                    "page content windows must start strictly later: {:?}", starts);
            }
            let page_height = doc.geometry.page_height;
            let windows = windows(&starts, page_height, doc.geometry.margin_bottom);
            let content_height =
                (page_height - doc.geometry.margin_top - doc.geometry.margin_bottom).max(1.0);
            let mut previous = 0usize;
            for (index, line) in doc.lines.iter().enumerate() {
                let page = page_of(line.visual_top, &windows);
                prop_assert!(page.is_some(), "line {} at {} is on no page: {:?}", index, line.visual_top, starts);
                let page = page.unwrap();
                prop_assert!(page >= previous, "page order must follow document order");
                previous = page;
                // A line fits in its page unless it is the page's first line
                // and taller than the page content (a single oversized line).
                let content_bottom = windows[page].2;
                let first_on_page = (line.visual_top - windows[page].0).abs() < 0.5;
                prop_assert!(
                    line.bottom <= content_bottom + 0.5 || (first_on_page && line.bottom - line.top > content_height),
                    "line {} at {}-{} spills past page {} (bottom {}): {:?}",
                    index, line.top, line.bottom, page, content_bottom, starts
                );
            }
        }

        /// An image that fits in a page is never cut by a page break.
        #[test]
        fn a_fitting_image_is_not_split(doc in document()) {
            let starts = paginate(&doc.lines, &doc.blocks, &doc.breaks, doc.geometry);
            let page_height = doc.geometry.page_height;
            let windows = windows(&starts, page_height, doc.geometry.margin_bottom);
            let content_height =
                (page_height - doc.geometry.margin_top - doc.geometry.margin_bottom).max(1.0);
            for (index, block) in doc.blocks.iter().enumerate() {
                let height = block.bottom - block.top;
                if height > content_height {
                    continue;
                }
                let page = page_of(block.top, &windows);
                prop_assert!(page.is_some(), "image {} is on no page", index);
                let page = page.unwrap();
                let at_page_top = (block.top - windows[page].0).abs() < 0.5;
                prop_assert!(
                    block.bottom <= windows[page].2 + 0.5 || at_page_top,
                    "image {} at {}-{} is split across page {} (bottom {}): {:?}",
                    index, block.top, block.bottom, page, windows[page].2, starts
                );
            }
        }
    }
}

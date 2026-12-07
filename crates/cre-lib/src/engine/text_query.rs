//! The text-interaction port (Phase 4).
//!
//! Word segmentation, the word under a point and the x-extent of a byte range
//! on one line come from parley's layout; another engine would answer the same
//! questions with its own text model. The port returns neutral values; the
//! upper layer keeps page/line bookkeeping, XPointer resolution and result
//! assembly.
//!
//! Method bodies are moved from `reading/text.rs` unchanged (pure moves), so
//! the golden f32 bit patterns prove the port did not alter behaviour.

use std::ops::Range;

use super::dom_port::DomRead;
use super::{Affinity, Cluster, Cursor, HtmlDocument, ParleySelection, PositionedLayoutItem};
use crate::NodeKey;

pub(crate) trait TextQuery: DomRead {
    /// The word containing layout byte `byte`, as a byte range in the block's
    /// layout text.
    fn word_range(&self, block: NodeKey, byte: usize) -> Option<Range<usize>>;
    /// The word under a point given in the block's local CSS coordinates.
    fn word_from_point(&self, block: NodeKey, x: f32, y: f32) -> Option<Range<usize>>;
    /// Device-pixel x extent of a byte range on one line.
    ///
    /// `line` is the line's byte range in the block's layout text, `line_left`
    /// the line's absolute left edge in chunk CSS pixels and `slice` the range
    /// inside the line. A whole-line range is measured from the painted glyph
    /// runs (justification included, hanging whitespace excluded — W7); any
    /// other range falls back to the selection geometry (W7).
    fn segment_x_bounds(
        &self,
        block: NodeKey,
        line_range: Range<usize>,
        line_left: f32,
        slice: Range<usize>,
        viewport_scale: f32,
    ) -> Option<(f32, f32)>;
    /// Origin of the block's content box (its padding and border inset) in
    /// chunk CSS pixels.
    fn content_origin(&self, block: NodeKey) -> Option<(f32, f32)>;
    /// Byte offset in the block's layout text for a point in the block's local
    /// CSS coordinates (relative to `content_origin`).
    fn text_offset_at_point(&self, block: NodeKey, x: f32, y: f32) -> Option<usize>;
}

impl TextQuery for HtmlDocument {
    fn word_range(&self, block: NodeKey, byte: usize) -> Option<Range<usize>> {
        let node = self.root_element().with(block.into_engine());
        let inline_layout = node.element_data()?.inline_layout_data.as_deref()?;
        if byte >= inline_layout.text.len() {
            return None;
        }
        let cluster = Cluster::from_byte_index(&inline_layout.layout, byte)?;

        let mut word_start_cluster = cluster;
        if !word_start_cluster.is_word_boundary() {
            word_start_cluster = word_start_cluster.previous_logical_word()?;
        }
        let start = word_start_cluster.text_range().start;
        let end = word_start_cluster
            .next_logical_word()
            .map(|boundary| boundary.text_range().start)
            .unwrap_or(inline_layout.text.len());
        (start < end).then_some(start..end)
    }

    fn word_from_point(&self, block: NodeKey, x: f32, y: f32) -> Option<Range<usize>> {
        let node = self.root_element().with(block.into_engine());
        let inline_layout = node.element_data()?.inline_layout_data.as_deref()?;
        let scale = inline_layout.layout.scale();
        let selection = ParleySelection::word_from_point(
            &inline_layout.layout,
            x * scale,
            (y - inline_layout.block_offset) * scale,
        );
        let range = selection.text_range();
        (range.start < range.end).then_some(range)
    }

    fn segment_x_bounds(
        &self,
        block: NodeKey,
        line_range: Range<usize>,
        line_left: f32,
        slice: Range<usize>,
        viewport_scale: f32,
    ) -> Option<(f32, f32)> {
        let node = self.root_element().with(block.into_engine());
        let inline_layout = node.element_data()?.inline_layout_data.as_deref()?;
        let layout = &inline_layout.layout;

        let (target_index, target_line) = (0..layout.len())
            .map(|line_number| (line_number, layout.get(line_number)))
            .filter_map(|(line_number, line)| line.map(|value| (line_number, value)))
            .find(|(_, line)| {
                let text_range = line.text_range();
                text_range.start <= line_range.start && text_range.end >= line_range.end
            })?;
        let line_metrics = target_line.metrics();
        // `bbox` is in the inline layout space, and `line_left` is already
        // shifted by the line's inline start. Subtract that start (offset +
        // inline_min_coord) before adding the absolute left. Without the
        // inline_min_coord part, a line next to a float (a drop cap) is shifted
        // right by the float width.
        let line_start = line_metrics.offset + line_metrics.inline_min_coord;

        let start_byte = line_range.start.saturating_add(slice.start);
        let end_byte = line_range.start.saturating_add(slice.end);
        if start_byte >= end_byte {
            return None;
        }

        // A range that covers the whole line is highlighted over the line's
        // painted glyphs. `Selection::geometry` reports a middle line's width
        // as its plain advance, which leaves out justification: in a justified
        // paragraph painting stretches the spaces out to the line's right edge,
        // so the highlight stopped short of the text, by a different amount on
        // every line (its free space). The positioned glyph runs carry the
        // justification and drop the hanging whitespace past the line end, so
        // their extent is what was drawn.
        if start_byte <= line_range.start && end_byte >= line_range.end {
            let mut left = f32::INFINITY;
            let mut right = f32::NEG_INFINITY;
            for item in target_line.items() {
                let PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                for glyph in run.positioned_glyphs() {
                    left = left.min(glyph.x);
                    right = right.max(glyph.x + glyph.advance);
                }
            }
            // The run includes the collapsible whitespace that hangs past the
            // line's end edge (nothing is painted there).
            let hanging = line_metrics.hanging_advance;
            if layout.is_rtl() {
                left += hanging;
            } else {
                right -= hanging;
            }
            if left.is_finite() && right.is_finite() && right > left {
                let x0 = line_left + (left - line_start);
                let x1 = line_left + (right - line_start);
                return Some((x0 * viewport_scale, x1 * viewport_scale));
            }
            // A line made of boxes only has no glyphs to measure; fall back to
            // the selection geometry below.
        }

        let start_cursor = Cursor::from_byte_index(layout, start_byte, Affinity::Upstream);
        let end_cursor = Cursor::from_byte_index(layout, end_byte, Affinity::Downstream);
        let selection = ParleySelection::new(start_cursor, end_cursor);

        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        for (bbox, line_idx) in selection.geometry(layout) {
            if line_idx != target_index {
                continue;
            }
            let x0 = line_left + ((bbox.x0 as f32) - line_start);
            let x1 = line_left + ((bbox.x1 as f32) - line_start);
            left = left.min(x0);
            left = left.min(x1);
            right = right.max(x0);
            right = right.max(x1);
        }
        if left.is_finite() && right.is_finite() && right > left {
            return Some((left * viewport_scale, right * viewport_scale));
        }
        None
    }

    fn content_origin(&self, block: NodeKey) -> Option<(f32, f32)> {
        let node = self.root_element().with(block.into_engine());
        node.element_data()?;
        let layout = node.unrounded_layout();
        let inset = layout.padding + layout.border;
        let origin = node.absolute_position(inset.left, inset.top);
        Some((origin.x, origin.y))
    }

    fn text_offset_at_point(&self, block: NodeKey, x: f32, y: f32) -> Option<usize> {
        let node = self.root_element().with(block.into_engine());
        node.text_offset_at_point(x, y)
    }
}

//! The text-interaction port (Phase 4).
//!
//! Word segmentation, the word under a point and the x-extent of a byte range
//! on one line come from parley's layout; another engine would answer the same
//! questions with its own text model. The port returns neutral values; the
//! upper layer keeps page/line bookkeeping, XPointer resolution and result
//! assembly.
//!
//! Method bodies are moved from `reading/text.rs` unchanged (pure moves), so
//! the contract tests' f32 bit patterns prove the port did not alter behaviour.

use std::ops::Range;

use crate::NodeKey;
use crate::dom_port::DomRead;

pub trait TextQuery: DomRead {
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

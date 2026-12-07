//! The text-interaction port (Phase 4).
//!
//! Word segmentation and the word under a point come from parley's layout;
//! another engine would answer the same questions with its own text model. The
//! port returns neutral byte ranges over the block's layout text; the upper
//! layer keeps page/line bookkeeping, XPointer resolution and result assembly.
//!
//! Method bodies are moved from `reading/text.rs` unchanged (pure moves), so
//! the golden f32 bit patterns prove the port did not alter behaviour.

use std::ops::Range;

use super::dom_port::DomRead;
use super::{Cluster, HtmlDocument, ParleySelection};
use crate::NodeKey;

pub(crate) trait TextQuery: DomRead {
    /// The word containing layout byte `byte`, as a byte range in the block's
    /// layout text.
    fn word_range(&self, block: NodeKey, byte: usize) -> Option<Range<usize>>;
    /// The word under a point given in the block's local CSS coordinates.
    fn word_from_point(&self, block: NodeKey, x: f32, y: f32) -> Option<Range<usize>>;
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
}

//! The read-only inline-layout port (Phase 3).
//!
//! Line collection and the layout-text → source-node mapping are the two
//! places that read parley's `TextLayout` (lines, glyph runs, clusters,
//! inline-box ids). Both now happen in this adapter and hand the upper layers
//! neutral values: [`InlineLine`] per laid-out line (text range, box geometry,
//! ink metrics, source element) and [`TextPiece`] per styled run (layout byte
//! range plus the source position of every character).
//!
//! The upper layer still builds `LineBox` and `LayoutTextMap`: the adapter
//! supplies primitives, not storage, and the iterators/callbacks stay lazy so
//! line collection does not gain an intermediate `Vec` beyond the one the old
//! code built.

use crate::NodeKey;
use crate::dom_port::DomRead;

/// One laid-out line of a block, in chunk coordinates.
#[derive(Clone, Debug)]
pub struct InlineLine {
    pub block: NodeKey,
    /// Byte range of the line inside the block's layout text.
    pub text: std::ops::Range<usize>,
    pub left: f32,
    pub right: f32,
    pub top: f32,
    /// `top`, extended to the element's own box top for a decorated first line.
    pub visual_top: f32,
    pub bottom: f32,
    /// Top of the line's actual glyph ink: the selection box starts here,
    /// measured from the glyphs the line contains, in any script.
    pub ink_top: f32,
    /// Bottom of the line's actual glyph ink. A descender can reach below the
    /// metric line box, so this is not `bottom`.
    pub ink_bottom: f32,
    /// Selection box bottom: the next line's ink top, so a paragraph's boxes
    /// tile; the last line of a block uses the metric line height.
    pub select_bottom: f32,
    /// The block's own box, used to shrink a formula token's selection box.
    pub own_top: f32,
    pub own_bottom: f32,
    /// Element whose style span owns the line's first cluster.
    pub source_element: Option<NodeKey>,
    /// The line is only the object replacement character of a replaced
    /// element (a picture placeholder), not text.
    pub placeholder: bool,
}

/// One styled run of a block's layout text, aligned to its source characters.
#[derive(Clone, Debug)]
pub struct TextPiece {
    /// Layout byte range of the run.
    pub range: std::ops::Range<usize>,
    /// Source position of each character in the run, in order; `None` for
    /// generated content (or text a transform made impossible to invert).
    pub chars: Vec<Option<(NodeKey, u32)>>,
}

/// Inline-layout reads the upper layers need.
pub trait InlineRead: DomRead {
    /// Visits every laid-out line of the document in layout order, without
    /// materializing them: the caller builds its own storage.
    fn for_each_inline_line(&self, visit: &mut impl FnMut(InlineLine));
    /// The styled runs of one block's layout text, when it has an inline
    /// layout.
    fn text_pieces(&self, block: NodeKey) -> Option<Vec<TextPiece>>;
    /// The element whose style span owns the character at layout byte `byte`.
    fn source_element_at(&self, block: NodeKey, byte: usize) -> Option<NodeKey>;
}

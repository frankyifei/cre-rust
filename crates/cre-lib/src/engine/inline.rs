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

use std::collections::{HashMap, HashSet};

use super::dom_port::BlitzNode;
use super::{ElementData, Node, NodeId, PositionedLayoutItem, Tag, element_is_tag};
use crate::NodeKey;

/// One laid-out line of a block, in chunk coordinates.
#[derive(Clone, Debug)]
pub(crate) struct InlineLine {
    pub(crate) block: NodeKey,
    /// Byte range of the line inside the block's layout text.
    pub(crate) text: std::ops::Range<usize>,
    pub(crate) left: f32,
    pub(crate) right: f32,
    pub(crate) top: f32,
    /// `top`, extended to the element's own box top for a decorated first line.
    pub(crate) visual_top: f32,
    pub(crate) bottom: f32,
    /// Top of the line's actual glyph ink.
    pub(crate) ink_top: f32,
    /// Selection box reference: the font-level ink top.
    pub(crate) select_top: f32,
    /// Selection box bottom: `select_top` grown to the metric line height.
    pub(crate) select_bottom: f32,
    /// The block's own box, used to shrink a formula token's selection box.
    pub(crate) own_top: f32,
    pub(crate) own_bottom: f32,
    /// Element whose style span owns the line's first cluster.
    pub(crate) source_element: Option<NodeKey>,
    /// The line is only the object replacement character of a replaced
    /// element (a picture placeholder), not text.
    pub(crate) placeholder: bool,
}

/// One styled run of a block's layout text, aligned to its source characters.
#[derive(Clone, Debug)]
pub(crate) struct TextPiece {
    /// Layout byte range of the run.
    pub(crate) range: std::ops::Range<usize>,
    /// Source position of each character in the run, in order; `None` for
    /// generated content (or text a transform made impossible to invert).
    pub(crate) chars: Vec<Option<(NodeKey, u32)>>,
}

/// Inline-layout reads the upper layers need.
pub(crate) trait InlineRead: super::dom_port::DomRead {
    /// Visits every laid-out line of the document in layout order, without
    /// materializing them: the caller builds its own storage.
    fn for_each_inline_line(&self, visit: &mut impl FnMut(InlineLine));
    /// The styled runs of one block's layout text, when it has an inline
    /// layout.
    fn text_pieces(&self, block: NodeKey) -> Option<Vec<TextPiece>>;
    /// The element whose style span owns the character at layout byte `byte`.
    fn source_element_at(&self, block: NodeKey, byte: usize) -> Option<NodeKey>;
}

impl InlineRead for super::HtmlDocument {
    fn source_element_at(&self, block: NodeKey, byte: usize) -> Option<NodeKey> {
        let node = self.root_element().with(block.into_engine());
        let inline_layout = node.element_data()?.inline_layout_data.as_deref()?;
        let target = byte.min(inline_layout.text.len());
        for layout_line in inline_layout.layout.lines() {
            let text_range = layout_line.text_range();
            if target < text_range.start || target >= text_range.end {
                continue;
            }
            for run in layout_line.runs() {
                for cluster in run.clusters() {
                    let cluster_range = cluster.text_range();
                    if target >= cluster_range.start && target < cluster_range.end {
                        return Some(NodeKey::from_engine(cluster.style().brush.id));
                    }
                }
            }
        }
        None
    }

    fn for_each_inline_line(&self, visit: &mut impl FnMut(InlineLine)) {
        walk_lines(BlitzNode::new(self.root_element()), visit);
    }

    fn text_pieces(&self, block: NodeKey) -> Option<Vec<TextPiece>> {
        let node = self.root_element().with(block.into_engine());
        text_pieces_of(node)
    }
}

fn is_replaced_element(element: &ElementData) -> bool {
    [
        Tag::Img,
        Tag::Svg,
        Tag::Video,
        Tag::Canvas,
        Tag::Object,
        Tag::Embed,
    ]
    .into_iter()
    .any(|tag| element_is_tag(element, tag))
}

fn walk_lines(node: BlitzNode<'_>, visit: &mut impl FnMut(InlineLine)) {
    if let Some(element) = node.0.element_data()
        && !is_replaced_element(element)
        && let Some(inline_layout) = element.inline_layout_data.as_deref()
    {
        let root_layout = node.0.unrounded_layout();
        let inset = root_layout.padding + root_layout.border;
        let origin_y = inset.top + inline_layout.block_offset;
        let has_top_decoration = root_layout.border.top + root_layout.padding.top > 0.0;
        let own_top = node.0.absolute_position(0.0, 0.0).y;
        let own_bottom = own_top + root_layout.size.height;
        let block = NodeKey::from_engine(node.0.id);
        for (line_index, line) in inline_layout.layout.lines().enumerate() {
            let metrics = line.metrics();
            let line_x = metrics.offset + metrics.inline_min_coord;
            let top = node
                .0
                .absolute_position(inset.left, origin_y + metrics.block_min_coord)
                .y;
            let bottom = node
                .0
                .absolute_position(inset.left, origin_y + metrics.block_max_coord)
                .y;
            // Parley's line box is quantized from the font's declared
            // metrics, while the painter draws at the glyphs' real positions.
            // The selection box uses one reference per font (`font_ink`), so
            // it does not move with the glyphs a line happens to contain. The
            // per-line glyph extent is still measured for the paint window.
            let mut ink_top = f32::INFINITY;
            let mut select_top = f32::INFINITY;
            let mut select_bottom = f32::NEG_INFINITY;
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                let run_style = run.run();
                let font = run_style.font();
                let Some(font_ink) = super::font_ink(font) else {
                    continue;
                };
                let scale = run_style.font_size() / font_ink.units_per_em;
                let baseline = node
                    .0
                    .absolute_position(inset.left, origin_y + run.baseline())
                    .y;
                let run_top = baseline - font_ink.top * scale;
                select_top = select_top.min(run_top);
                select_bottom = select_bottom.max(run_top + (bottom - top));
                for glyph in run.positioned_glyphs() {
                    let Some((_, y_max)) = super::glyph_bounds(font, glyph.id as u16) else {
                        continue;
                    };
                    // parley_engine stores glyph.y relative to the baseline
                    // (its positioned_glyphs adds run.baseline), while
                    // cre-paint places the outline there too. The outline's
                    // y-down displacement is -font-space y, so a CFF/TrueType
                    // bound above the baseline becomes a negative y-offset.
                    let baseline = node.0.absolute_position(inset.left, origin_y + glyph.y).y;
                    ink_top = ink_top.min(baseline - f32::from(y_max) * scale);
                }
            }
            if !ink_top.is_finite() {
                ink_top = top;
            }
            if !select_top.is_finite() {
                select_top = top;
                select_bottom = bottom;
            }
            let left = node
                .0
                .absolute_position(inset.left + line_x, origin_y + metrics.block_min_coord)
                .x;
            let right = node
                .0
                .absolute_position(
                    inset.left + metrics.offset + metrics.inline_max_coord,
                    origin_y + metrics.block_min_coord,
                )
                .x;
            let source_element = line.runs().find_map(|run| {
                run.clusters()
                    .next()
                    .map(|cluster| NodeKey::from_engine(cluster.style().brush.id))
            });
            let visual_top = if line_index == 0 && has_top_decoration {
                top.min(node.0.absolute_position(0.0, 0.0).y)
            } else {
                top
            };
            let text = line.text_range();
            // An inline replaced element (an `<img>`, an inline `<svg>`) is a
            // line of its own that holds only the object replacement character
            // U+FFFC. Blitz reports its rect through `collect_content_boxes`,
            // which is what paginates it; keeping the placeholder line as well
            // produced two page starts for one tall picture (a blank page
            // followed by the picture). crengine has no text for it either.
            //
            // The line's node is the anonymous block that wraps the picture, so
            // neither its tag nor its box says "image": the text is the only
            // signal. TODO(upstream): drop this check once Blitz exposes a
            // replaced line (or stops laying the placeholder out as text).
            let placeholder = inline_layout.text.get(text.clone()).is_some_and(|text| {
                text.contains('\u{FFFC}')
                    && text
                        .chars()
                        .all(|ch| ch == '\u{FFFC}' || ch.is_whitespace())
            });
            visit(InlineLine {
                block,
                text,
                left,
                right,
                top,
                visual_top,
                bottom,
                ink_top,
                select_top,
                select_bottom,
                own_top,
                own_bottom,
                source_element,
                placeholder,
            });
        }
    }
    if let Some(children) = node.0.layout_children.borrow().as_ref() {
        for child in children.iter() {
            walk_lines(BlitzNode::new(node.0.with(*child)), visit);
        }
    }
}

fn text_pieces_of(node: &Node) -> Option<Vec<TextPiece>> {
    let inline_layout = node.element_data()?.inline_layout_data.as_deref()?;
    // Merge contiguous clusters with the same brush into one run: the cursor
    // below aligns text per run, exactly as the old per-cluster loop did.
    let mut runs: Vec<(std::ops::Range<usize>, NodeId)> = Vec::new();
    for line in inline_layout.layout.lines() {
        for run in line.runs() {
            for cluster in run.clusters() {
                let brush = cluster.style().brush.id;
                let range = cluster.text_range();
                match runs.last_mut() {
                    Some((last, last_brush)) if *last_brush == brush && last.end == range.start => {
                        last.end = range.end;
                    }
                    _ => runs.push((range, brush)),
                }
            }
        }
    }
    let mut brushes = runs.iter().map(|(_, brush)| *brush).collect::<HashSet<_>>();
    // Out-of-flow boxes (a float such as a drop cap) also own text, but their
    // text is not part of this block's layout text, so they produce no run
    // here. Their inline-box id is still the element that owns the text;
    // stopping at it keeps that text out of the parent's cursor.
    brushes.extend(
        inline_layout
            .layout
            .inline_boxes()
            .map(|inline_box| NodeId::from_u64(inline_box.id)),
    );
    let mut cursors: HashMap<NodeId, RunTextCursor> = HashMap::new();
    let mut pieces = Vec::with_capacity(runs.len());
    for (range, brush) in runs {
        let cursor = cursors
            .entry(brush)
            .or_insert_with(|| RunTextCursor::new(node, brush, &brushes));
        let text = inline_layout.text.get(range.clone())?;
        let chars = cursor.align(text);
        pieces.push(TextPiece { range, chars });
    }
    Some(pieces)
}

/// Walks the text nodes owned by one brush element in document order, matching
/// the runs parley produced for that element.
struct RunTextCursor {
    nodes: Vec<(NodeId, Vec<char>)>,
    node_index: usize,
    char_index: usize,
}

impl RunTextCursor {
    fn new(root: &Node, element: NodeId, brushes: &HashSet<NodeId>) -> Self {
        let mut ids = Vec::new();
        collect_owned_text_nodes(root.with(element), false, brushes, &mut ids);
        let nodes = ids
            .into_iter()
            .filter_map(|id| {
                let content = root.with(id).text_data()?.content.clone();
                Some((id, content.chars().collect::<Vec<_>>()))
            })
            .collect();
        Self {
            nodes,
            node_index: 0,
            char_index: 0,
        }
    }

    fn position(&self) -> Option<(NodeId, u32)> {
        let (node_id, chars) = self.nodes.get(self.node_index)?;
        Some((*node_id, self.char_index.min(chars.len()) as u32))
    }

    /// Maps each char of `text` to the source character it came from. Chars the
    /// layout added, or transformed beyond recognition, become `None`; they do
    /// not consume source text.
    fn align(&mut self, text: &str) -> Vec<Option<(NodeKey, u32)>> {
        if text == "\n" {
            // A `<br>` run: it consumes no character of the surrounding node.
            return vec![
                self.position()
                    .map(|(node, offset)| (NodeKey::from_engine(node), offset)),
            ];
        }
        let mut out = Vec::with_capacity(text.chars().count());
        for run_char in text.chars() {
            loop {
                let Some((node_id, chars)) = self.nodes.get(self.node_index) else {
                    out.push(None);
                    break;
                };
                if self.char_index >= chars.len() {
                    self.node_index += 1;
                    self.char_index = 0;
                    continue;
                }
                let node_char = chars[self.char_index];
                if run_char.is_whitespace() {
                    out.push(Some((
                        NodeKey::from_engine(*node_id),
                        self.char_index as u32,
                    )));
                    if node_char.is_whitespace() {
                        while self.char_index < chars.len()
                            && chars[self.char_index].is_whitespace()
                        {
                            self.char_index += 1;
                        }
                    }
                    // Otherwise the space was collapsed in between two nodes.
                    break;
                }
                if node_char.is_whitespace() {
                    // Parley dropped this whitespace when it built the text.
                    while self.char_index < chars.len() && chars[self.char_index].is_whitespace() {
                        self.char_index += 1;
                    }
                    continue;
                }
                if !chars_equal_fold(node_char, run_char) {
                    if self.char_index == 0 {
                        // A text node that did not contribute to the layout
                        // (for example under `display: none`) never matches the
                        // run. Skip it and keep looking in this element's next
                        // text node; the run may continue there.
                        self.node_index += 1;
                        self.char_index = 0;
                        continue;
                    }
                    out.push(None);
                    break;
                }
                out.push(Some((
                    NodeKey::from_engine(*node_id),
                    self.char_index as u32,
                )));
                self.char_index += 1;
                break;
            }
        }
        out
    }
}

/// Text nodes that belong to `element`'s style span: its text descendants,
/// stopping at elements that opened a span of their own (they are runs with a
/// different brush). Elements that did not push a span (`display: contents`)
/// are transparent, so their text stays with the ancestor.
fn collect_owned_text_nodes(
    node: &Node,
    nested: bool,
    brushes: &HashSet<NodeId>,
    out: &mut Vec<NodeId>,
) {
    for child in node.children.iter().copied() {
        let child_node = node.with(child);
        if child_node.is_text_node() {
            if !nested {
                out.push(child);
            }
        } else if child_node.element_data().is_some() {
            collect_owned_text_nodes(child_node, nested || brushes.contains(&child), brushes, out);
        }
    }
}

fn chars_equal_fold(left: char, right: char) -> bool {
    if left == right || left.eq_ignore_ascii_case(&right) {
        return true;
    }
    let mut left = left.to_lowercase();
    let mut right = right.to_lowercase();
    match (left.next(), left.next(), right.next(), right.next()) {
        (Some(left), None, Some(right), None) => left == right,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_folding_matches_ascii_and_single_char_lowercase() {
        assert!(chars_equal_fold('A', 'a'));
        assert!(chars_equal_fold('\u{c9}', '\u{e9}'));
        assert!(!chars_equal_fold('a', 'b'));
    }
}

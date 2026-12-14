//! A second, test-only engine: plain text with a fixed character width.
//!
//! `TextOnlyEngine` implements the same ports as the Blitz adapter with
//! deliberately simple semantics: one fixed-width font, fixed lines, no CSS.
//! It exists to prove the abstraction - if a contract cannot be expressed for
//! it, the port leaked a Blitz assumption (Phase 6). It is `#[cfg(test)]` code
//! and never ships.

use crate::engine::{
    AttrName, DomNode, DomRead, DomRect, InlineLine, InlineRead, LayoutEngine, LayoutRequest,
    NodeKey, PaintRequest, RenderCommand, Scene, SelectorHandle, Tag, TextPiece, TextQuery,
};

const CHAR_WIDTH: f32 = 9.0;
const LINE_HEIGHT: f32 = 20.0;
const BLOCK_GAP: f32 = 10.0;

/// Characters per visual line at the contract's page width.
fn chars_per_line() -> usize {
    (600.0 / CHAR_WIDTH) as usize
}

fn lines_for(inline: &str) -> usize {
    inline.chars().count().div_ceil(chars_per_line()).max(1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Element,
    Text,
}

struct NodeData {
    parent: Option<usize>,
    children: Vec<usize>,
    kind: Kind,
    tag: &'static str,
    text: String,
    /// Visible inline text, for blocks that have one.
    inline: Option<String>,
    /// Top of the block's own box in chunk coordinates.
    top: f32,
}

pub(crate) struct TextDoc {
    nodes: Vec<NodeData>,
    /// Index of every block that carries inline text, in document order.
    blocks: Vec<usize>,
    /// Page origin, subtracted from DOM boxes the way a real engine's scroll
    /// moves the viewport.
    scroll_y: f32,
}

pub(crate) struct TextOnlyEngine;

/// The plain-text engine needs no font registry.
#[derive(Clone)]
pub(crate) struct TextFonts;

impl LayoutEngine for TextOnlyEngine {
    type Doc = TextDoc;
    type Fonts = TextFonts;

    fn create_fonts(
        _fonts: &[crate::engine::FontBytes],
        _preferred_family: Option<&str>,
    ) -> TextFonts {
        TextFonts
    }

    fn create(request: &LayoutRequest<'_>, _fonts: &Self::Fonts) -> TextDoc {
        let mut doc = TextDoc {
            nodes: Vec::new(),
            blocks: Vec::new(),
            scroll_y: 0.0,
        };
        let html = doc.push_node(None, Kind::Element, "html", String::new());
        let body = doc.push_node(Some(html), Kind::Element, "body", String::new());
        doc.nodes[html].children.push(body);

        let mut top = BLOCK_GAP;
        let mut rest = request.html;
        while let Some(open) = rest.find("<p") {
            let Some(gt) = rest[open..].find('>') else {
                break;
            };
            let content_start = open + gt + 1;
            let Some(close) = rest[content_start..].find("</p>") else {
                break;
            };
            let content = &rest[content_start..content_start + close];
            rest = &rest[content_start + close + "</p>".len()..];

            let paragraph = doc.push_node(Some(body), Kind::Element, "p", String::new());
            doc.nodes[body].children.push(paragraph);
            let visible = doc.parse_inline(paragraph, content);
            let lines = lines_for(&visible);
            doc.nodes[paragraph].inline = Some(visible);
            doc.nodes[paragraph].top = top;
            doc.blocks.push(paragraph);
            top += lines as f32 * LINE_HEIGHT + BLOCK_GAP;
        }
        doc
    }

    fn settle(_doc: &mut TextDoc) {}

    fn scroll(doc: &mut TextDoc, y: f64) {
        doc.scroll_y = y as f32;
    }

    fn paint(_doc: &mut TextDoc, _request: &mut PaintRequest<'_>, scene: &mut Scene) {
        // The contracts only require a non-empty, deterministic scene, so one
        // command proves `paint` ran. A real engine records its page here.
        scene.commands.push(RenderCommand::PopLayer);
    }
}

impl TextDoc {
    fn push_node(
        &mut self,
        parent: Option<usize>,
        kind: Kind,
        tag: &'static str,
        text: String,
    ) -> usize {
        self.nodes.push(NodeData {
            parent,
            children: Vec::new(),
            kind,
            tag,
            text,
            inline: None,
            top: 0.0,
        });
        self.nodes.len() - 1
    }

    /// Parses a paragraph's inline HTML. A nested `<span>` becomes an element
    /// subtree whose text is not part of the block's inline text; everything
    /// else becomes direct text children. Returns the visible inline text.
    fn parse_inline(&mut self, paragraph: usize, content: &str) -> String {
        let mut visible = String::new();
        let mut rest = content;
        while let Some(open) = rest.find('<') {
            self.add_text(paragraph, &rest[..open], &mut visible);
            let Some(gt) = rest[open..].find('>') else {
                self.add_text(paragraph, &rest[open..], &mut visible);
                return visible;
            };
            let element_start = open + gt + 1;
            let Some(close) = rest[element_start..].find("</span>") else {
                // An element this engine does not model: its text stays
                // part of nothing, like unknown generated content.
                return visible;
            };
            let span = self.push_node(Some(paragraph), Kind::Element, "span", String::new());
            self.nodes[paragraph].children.push(span);
            let inner = &rest[element_start..element_start + close];
            let hidden = self.push_node(Some(span), Kind::Text, "", inner.to_string());
            self.nodes[span].children.push(hidden);
            rest = &rest[element_start + close + "</span>".len()..];
        }
        self.add_text(paragraph, rest, &mut visible);
        visible
    }

    fn add_text(&mut self, paragraph: usize, raw: &str, visible: &mut String) {
        if raw.is_empty() {
            return;
        }
        let node = self.push_node(Some(paragraph), Kind::Text, "", raw.to_string());
        self.nodes[paragraph].children.push(node);
        visible.push_str(raw);
    }

    fn block_index(&self, key: NodeKey) -> Option<usize> {
        let index = key.as_raw() as usize;
        self.nodes.get(index)?.inline.as_ref()?;
        Some(index)
    }

    /// Byte range of visual line `line` inside a block's inline text.
    fn line_range(&self, inline: &str, line: usize) -> std::ops::Range<usize> {
        let per_line = chars_per_line();
        let start = inline
            .char_indices()
            .nth(line * per_line)
            .map_or(inline.len(), |(byte, _)| byte);
        let end = inline
            .char_indices()
            .nth((line + 1) * per_line)
            .map_or(inline.len(), |(byte, _)| byte);
        start..end
    }

    fn visible_children(&self, block: usize) -> impl Iterator<Item = (NodeKey, &str)> + '_ {
        self.nodes[block].children.iter().filter_map(|child| {
            let node = &self.nodes[*child];
            (node.kind == Kind::Text)
                .then_some((NodeKey::from_raw(*child as u64), node.text.as_str()))
        })
    }
}

// ---------------------------------------------------------------- DOM port

#[derive(Clone, Copy)]
pub(crate) struct TextNode<'a> {
    doc: &'a TextDoc,
    index: usize,
}

impl<'a> DomNode<'a> for TextNode<'a> {
    fn key(self) -> NodeKey {
        NodeKey::from_raw(self.index as u64)
    }

    fn parent(self) -> Option<Self> {
        Some(TextNode {
            doc: self.doc,
            index: self.doc.nodes[self.index].parent?,
        })
    }

    fn children(self) -> impl Iterator<Item = Self> + 'a {
        let doc = self.doc;
        let index = self.index;
        doc.nodes[index]
            .children
            .iter()
            .map(move |child| TextNode { doc, index: *child })
    }

    fn layout_children_len(self) -> usize {
        0
    }

    fn layout_child(self, _index: usize) -> Option<Self> {
        None
    }

    fn is_element(self) -> bool {
        self.doc.nodes[self.index].kind == Kind::Element
    }

    fn is_text_node(self) -> bool {
        self.doc.nodes[self.index].kind == Kind::Text
    }

    fn is_anonymous(self) -> bool {
        false
    }

    fn is_tag(self, tag: Tag) -> bool {
        match tag {
            Tag::Body => self.doc.nodes[self.index].tag == "body",
            Tag::Span => self.doc.nodes[self.index].tag == "span",
            _ => false,
        }
    }

    fn tag_name(self) -> Option<&'a str> {
        let node = &self.doc.nodes[self.index];
        (node.kind == Kind::Element).then_some(node.tag)
    }

    fn inline_root(self) -> Option<Self> {
        let mut current = Some(self);
        while let Some(node) = current {
            if node.doc.nodes[node.index].inline.is_some() {
                return Some(node);
            }
            current = node.parent();
        }
        None
    }

    fn attr(self, _name: AttrName) -> Option<&'a str> {
        None
    }

    fn text(self) -> Option<&'a str> {
        let node = &self.doc.nodes[self.index];
        (node.kind == Kind::Text).then_some(node.text.as_str())
    }

    fn inline_text(self) -> Option<&'a str> {
        self.doc.nodes[self.index].inline.as_deref()
    }

    fn box_vertical_bounds(self) -> Option<(f32, f32)> {
        let node = &self.doc.nodes[self.index];
        let inline = node.inline.as_deref()?;
        Some((node.top, node.top + lines_for(inline) as f32 * LINE_HEIGHT))
    }

    fn matches_selector(self, _selector: &SelectorHandle) -> bool {
        false
    }

    fn outer_html(self) -> String {
        let node = &self.doc.nodes[self.index];
        match node.kind {
            Kind::Text => node.text.clone(),
            Kind::Element => format!("<{}>{}</{}>", node.tag, node.text, node.tag),
        }
    }
}

impl DomRead for TextDoc {
    type Node<'a>
        = TextNode<'a>
    where
        Self: 'a;

    fn root(&self) -> TextNode<'_> {
        TextNode {
            doc: self,
            index: 0,
        }
    }

    fn node(&self, key: NodeKey) -> TextNode<'_> {
        TextNode {
            doc: self,
            index: key.as_raw() as usize,
        }
    }

    fn client_rect(&self, key: NodeKey) -> Option<DomRect> {
        let node = self.nodes.get(key.as_raw() as usize)?;
        let inline = node.inline.as_deref()?;
        Some(DomRect {
            x: 0.0,
            y: f64::from(node.top - self.scroll_y),
            width: f64::from(chars_per_line() as f32 * CHAR_WIDTH),
            height: f64::from(lines_for(inline) as f32 * LINE_HEIGHT),
        })
    }

    fn client_rects(&self, key: NodeKey) -> Vec<DomRect> {
        self.client_rect(key).into_iter().collect()
    }

    fn parse_selector(&self, _text: &str) -> Option<SelectorHandle> {
        None
    }
}

// ------------------------------------------------------------- inline port

impl InlineRead for TextDoc {
    fn for_each_inline_line(&self, visit: &mut impl FnMut(InlineLine)) {
        for &block in &self.blocks {
            let node = &self.nodes[block];
            let Some(inline) = node.inline.as_deref() else {
                continue;
            };
            let lines = lines_for(inline);
            let source_element = self.visible_children(block).next().map(|(key, _)| key);
            for line in 0..lines {
                let text = self.line_range(inline, line);
                let chars = inline[text.clone()].chars().count();
                let line_top = node.top + line as f32 * LINE_HEIGHT;
                let right = chars as f32 * CHAR_WIDTH;
                visit(InlineLine {
                    block: NodeKey::from_raw(block as u64),
                    text,
                    left: 0.0,
                    right,
                    top: line_top,
                    visual_top: line_top,
                    bottom: line_top + LINE_HEIGHT,
                    ink_top: line_top,
                    ink_bottom: line_top + LINE_HEIGHT,
                    select_bottom: line_top + LINE_HEIGHT,
                    own_top: node.top,
                    own_bottom: node.top + lines as f32 * LINE_HEIGHT,
                    source_element,
                    placeholder: false,
                });
            }
        }
    }

    fn text_pieces(&self, block: NodeKey) -> Option<Vec<TextPiece>> {
        let index = self.block_index(block)?;
        let mut offset = 0usize;
        let mut pieces = Vec::new();
        for child in &self.nodes[index].children {
            let node = &self.nodes[*child];
            if node.kind != Kind::Text {
                continue;
            }
            let key = NodeKey::from_raw(*child as u64);
            let chars = node
                .text
                .char_indices()
                .enumerate()
                .map(|(position, _)| Some((key, position as u32)))
                .collect();
            let len = node.text.len();
            pieces.push(TextPiece {
                range: offset..offset + len,
                chars,
            });
            offset += len;
        }
        Some(pieces)
    }

    fn source_element_at(&self, block: NodeKey, byte: usize) -> Option<NodeKey> {
        let index = self.block_index(block)?;
        let inline_len = self.nodes[index].inline.as_ref()?.len();
        let byte = byte.min(inline_len);
        let mut offset = 0usize;
        let mut last = None;
        for (key, text) in self.visible_children(index) {
            let end = offset + text.len();
            if byte < end {
                return Some(key);
            }
            last = Some(key);
            offset = end;
        }
        last.or(Some(block))
    }
}

// --------------------------------------------------------------- text port

impl TextQuery for TextDoc {
    fn word_range(&self, block: NodeKey, byte: usize) -> Option<std::ops::Range<usize>> {
        let index = self.block_index(block)?;
        word_range_of(self.nodes[index].inline.as_deref()?, byte)
    }

    fn word_from_point(&self, block: NodeKey, x: f32, y: f32) -> Option<std::ops::Range<usize>> {
        let byte = self.text_offset_at_point(block, x, y)?;
        self.word_range(block, byte)
    }

    fn segment_x_bounds(
        &self,
        block: NodeKey,
        line: std::ops::Range<usize>,
        line_left: f32,
        slice: std::ops::Range<usize>,
        viewport_scale: f32,
    ) -> Option<(f32, f32)> {
        let index = self.block_index(block)?;
        let inline = self.nodes[index].inline.as_deref()?;
        let line_text = inline.get(line)?;
        if slice.start >= slice.end || slice.end > line_text.len() {
            return None;
        }
        if !line_text.is_char_boundary(slice.start) || !line_text.is_char_boundary(slice.end) {
            return None;
        }
        let before_start = line_text[..slice.start].chars().count();
        let before_end = line_text[..slice.end].chars().count();
        let x0 = (line_left + before_start as f32 * CHAR_WIDTH) * viewport_scale;
        let x1 = (line_left + before_end as f32 * CHAR_WIDTH) * viewport_scale;
        (x1 > x0).then_some((x0, x1))
    }

    fn content_origin(&self, block: NodeKey) -> Option<(f32, f32)> {
        let index = self.block_index(block)?;
        Some((0.0, self.nodes[index].top))
    }

    fn text_offset_at_point(&self, block: NodeKey, x: f32, y: f32) -> Option<usize> {
        let index = self.block_index(block)?;
        let inline = self.nodes[index].inline.as_deref()?;
        let lines = lines_for(inline);
        let per_line = chars_per_line();
        let line = ((y / LINE_HEIGHT).floor().max(0.0) as usize).min(lines - 1);
        let char_in_line = ((x / CHAR_WIDTH).floor().max(0.0) as usize).min(per_line - 1);
        let char_index = (line * per_line + char_in_line).min(inline.chars().count() - 1);
        Some(
            inline
                .char_indices()
                .nth(char_index)
                .map_or(inline.len(), |(byte, _)| byte),
        )
    }
}

/// The maximal run of non-whitespace around `byte`; a point on whitespace
/// resolves to the following word, else the preceding one.
fn word_range_of(text: &str, byte: usize) -> Option<std::ops::Range<usize>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    if chars.is_empty() {
        return None;
    }
    let mut index = chars
        .iter()
        .position(|(offset, _)| *offset >= byte)
        .unwrap_or(chars.len() - 1)
        .min(chars.len() - 1);
    if chars[index].1.is_whitespace() {
        if let Some(next) = chars[index + 1..]
            .iter()
            .position(|(_, ch)| !ch.is_whitespace())
        {
            index += next + 1;
        } else {
            index = chars[..index]
                .iter()
                .rposition(|(_, ch)| !ch.is_whitespace())?;
        }
    }
    let mut start = index;
    while start > 0 && !chars[start - 1].1.is_whitespace() {
        start -= 1;
    }
    let mut end = index + 1;
    while end < chars.len() && !chars[end].1.is_whitespace() {
        end += 1;
    }
    let start_byte = chars[start].0;
    let end_byte = chars.get(end).map_or(text.len(), |(offset, _)| *offset);
    (start_byte < end_byte).then_some(start_byte..end_byte)
}

#[test]
fn text_only_engine_passes_the_contracts() {
    let (fonts, _) = super::contracts::fonts();
    let engine_fonts = <TextOnlyEngine as LayoutEngine>::create_fonts(&fonts, None);
    let request = super::contracts::request(super::contracts::CONTRACT_HTML, &fonts);
    let mut doc = <TextOnlyEngine as LayoutEngine>::create(&request, &engine_fonts);
    <TextOnlyEngine as LayoutEngine>::settle(&mut doc);

    super::contracts::contract_xpointer_round_trip(&doc);
    super::contracts::contract_line_table(&doc);
    super::contracts::contract_word_highlight(&doc);
    super::contracts::contract_hidden_text(&doc);
    super::contracts::contract_lifecycle::<TextOnlyEngine>();
}

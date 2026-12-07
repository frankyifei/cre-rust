use std::collections::{HashMap, HashSet};

use crate::engine::{AttrName, DomNode, DomRead, Tag, TextLayout};
use anyhow::{Context, Result, bail};

use crate::pagination::position::{PathSegment, TextPosition, parse_text_position};
use crate::{
    LineBox, NodeKey,
    pagination::windows::{PageWindow, page_containing},
};

pub(crate) fn xpointer_from_page<D: DomRead>(
    doc: &D,
    lines: &[LineBox],
    windows: &[PageWindow],
    page: usize,
) -> Result<String> {
    // A page whose only content is a picture has no line to anchor to; point at
    // the element instead, which is what crengine does for those pages and what
    // makes bookmarks and the last-read position work on a comic.
    let position = match position_for_page(doc, lines, windows, page) {
        Ok(position) => position,
        Err(text_error) => element_position_for_page(doc, windows, page)
            .map_err(|element_error| element_error.context(text_error.to_string()))?,
    };
    Ok(position.to_xpointer())
}

pub(crate) fn page_from_xpointer<D: DomRead>(
    doc: &D,
    lines: &[LineBox],
    layout_maps: &TextMapCache,
    windows: &[PageWindow],
    xpointer: &str,
) -> Result<usize> {
    let position = parse_text_position(xpointer)?;
    if position.element {
        let element = resolve_element_position(doc, &position)?;
        return page_for_element(doc, element, windows);
    }
    page_for_text_position(doc, lines, layout_maps, &position, windows)
}

fn position_for_page<D: DomRead>(
    doc: &D,
    lines: &[LineBox],
    windows: &[PageWindow],
    page: usize,
) -> Result<TextPosition> {
    let line = line_for_page(lines, windows, page)?;
    // The same mapping the word positions use: a page start and the words on
    // that page cannot disagree.
    let cache = TextMapCache::default();
    position_for_line_offset(doc, &cache, line, 0)
        .or_else(|_| fallback_position_for_line(doc, line))
}
pub(crate) fn line_for_page<'a>(
    lines: &'a [LineBox],
    windows: &[PageWindow],
    page: usize,
) -> Result<&'a LineBox> {
    let Some(index) = page.checked_sub(1) else {
        bail!("page numbers are 1-based");
    };
    let Some(window) = windows.get(index) else {
        bail!("page {page} is outside 1..={}", windows.len());
    };

    // Prefer a line that actually carries text: the first box of a page can be
    // an empty line (e.g. the box of a wrapper element), which has no source
    // position and would leave the page without an XPointer at all.
    let mut fallback = None;
    for line in lines {
        if !window.owns_top(line.top) {
            continue;
        }
        if line.text_end > line.text_start {
            return Ok(line);
        }
        fallback = fallback.or(Some(line));
    }
    fallback.context("page has no line box that can produce an XPointer")
}

fn fallback_position_for_line<D: DomRead>(doc: &D, line: &LineBox) -> Result<TextPosition> {
    let element = nearest_real_element(doc, line.node_id)
        .with_context(|| "page line has no text node or element that can produce an XPointer")?;
    position_for_text_node(doc, element, 0)
}

/// Exact mapping between a block's inline layout text and its source text
/// nodes, built from parley's runs.
///
/// Every run carries the brush of the element whose style span pushed its
/// text (`Cluster::style().brush`). Replaying the runs in layout order over
/// the text nodes that element owns recovers, for every layout character, the
/// text node and codepoint offset it came from. This is the only mapping the
/// XPointer code uses: it is derived from the same data blitz laid out, so it
/// cannot drift from what is rendered. Characters added by generated content
/// (or changed by a text-transform that cannot be inverted) are stored as
/// `None` and skipped when converting a position.
pub(crate) struct LayoutTextMap {
    /// `(layout byte offset, source position)` per character, in layout order.
    chars: Vec<(usize, Option<(NodeKey, u32)>)>,
    /// `(codepoint offset, layout byte offset, byte length)` per text node, in
    /// layout order. Used for the inverse direction.
    nodes: HashMap<NodeKey, Vec<(u32, usize, usize)>>,
}

impl LayoutTextMap {
    pub(crate) fn new<D: DomRead>(doc: &D, inline_layout: &TextLayout) -> Option<Self> {
        let mut pieces: Vec<(std::ops::Range<usize>, NodeKey)> = Vec::new();
        for line in inline_layout.layout.lines() {
            for run in line.runs() {
                for cluster in run.clusters() {
                    let brush = NodeKey::from_engine(cluster.style().brush.id);
                    let range = cluster.text_range();
                    match pieces.last_mut() {
                        Some((last, last_brush))
                            if *last_brush == brush && last.end == range.start =>
                        {
                            last.end = range.end;
                        }
                        _ => pieces.push((range, brush)),
                    }
                }
            }
        }
        let runs = pieces;
        let mut brushes = runs.iter().map(|(_, brush)| *brush).collect::<HashSet<_>>();
        // Out-of-flow boxes (a float such as a drop cap) also own text, but
        // their text is not part of this block's layout text, so they produce
        // no run here. Their inline-box id is still the element that owns the
        // text; stopping at it keeps that text out of the parent's cursor.
        brushes.extend(
            inline_layout
                .layout
                .inline_boxes()
                .map(|inline_box| NodeKey::from_raw(inline_box.id)),
        );
        let mut cursors: HashMap<NodeKey, RunTextCursor> = HashMap::new();
        let mut chars = Vec::new();
        let mut nodes: HashMap<NodeKey, Vec<(u32, usize, usize)>> = HashMap::new();
        for (range, brush) in runs {
            let cursor = cursors
                .entry(brush)
                .or_insert_with(|| RunTextCursor::new(doc, brush, &brushes));
            let text = inline_layout.text.get(range.clone())?;
            let mapping = cursor.align(text);
            for (char_index, (byte, character)) in text.char_indices().enumerate() {
                let position = mapping.get(char_index).copied().flatten();
                if let Some((node_id, offset)) = position {
                    nodes.entry(node_id).or_default().push((
                        offset,
                        range.start + byte,
                        character.len_utf8(),
                    ));
                }
                chars.push((range.start + byte, position));
            }
        }
        chars.sort_by_key(|(byte, _)| *byte);
        chars.dedup_by_key(|(byte, _)| *byte);
        for entries in nodes.values_mut() {
            entries.sort_by_key(|(offset, _, _)| *offset);
        }
        Some(Self { chars, nodes })
    }

    /// Text nodes that produced at least one layout character.
    pub(crate) fn source_nodes(&self) -> impl Iterator<Item = NodeKey> + '_ {
        self.nodes.keys().copied()
    }

    /// Source position for a layout byte offset. A `None` character (generated
    /// content) resolves to the next real character; past the end of the block
    /// it resolves to one past the last source character.
    pub(crate) fn position_at(&self, byte: usize) -> Option<(NodeKey, u32)> {
        let index = self.chars.partition_point(|(offset, _)| *offset < byte);
        if let Some((_, Some(position))) = self.chars.get(index) {
            return Some(*position);
        }
        if let Some((_, position)) = self.chars[index..]
            .iter()
            .find(|(_, position)| position.is_some())
        {
            return *position;
        }
        let (_, position) = self.chars[..index]
            .iter()
            .rev()
            .find(|(_, position)| position.is_some())?;
        let (node_id, offset) = (*position)?;
        Some((node_id, offset.saturating_add(1)))
    }

    /// Source position after the last real character before `byte`. Used for a
    /// word's end: the character at `byte` is the boundary after the word and
    /// may belong to the next text node, while the position after the word's
    /// own last character stays in the same node.
    pub(crate) fn position_after(&self, byte: usize) -> Option<(NodeKey, u32)> {
        let index = self.chars.partition_point(|(offset, _)| *offset < byte);
        let (_, position) = self.chars[..index]
            .iter()
            .rev()
            .find(|(_, position)| position.is_some())?;
        let (node_id, offset) = (*position)?;
        Some((node_id, offset.saturating_add(1)))
    }

    /// Layout byte offset of a source position. A position inside collapsed
    /// whitespace resolves to the next visible character; at the end of a node
    /// it resolves to the byte after its last character.
    pub(crate) fn layout_offset(&self, node_id: NodeKey, codepoint_offset: u32) -> Option<usize> {
        let entries = self.nodes.get(&node_id)?;
        match entries.binary_search_by_key(&codepoint_offset, |(offset, _, _)| *offset) {
            Ok(index) => Some(entries[index].1),
            Err(index) => {
                if let Some((_, byte, _)) = entries.get(index) {
                    Some(*byte)
                } else {
                    let (_, byte, length) = *entries.last()?;
                    Some(byte + length)
                }
            }
        }
    }
}

/// Cache of per-block layout maps for one active chunk.
///
/// Building a `LayoutTextMap` walks every cluster of the block and clones the
/// text of every node it maps, and callers ask for the same block's map once
/// per line or per character. The cache keeps the most recent
/// `TEXT_MAP_CACHE_LIMIT` blocks; entries die with the `ActiveChunk` when its
/// DOM is replaced.
#[derive(Default)]
pub(crate) struct TextMapCache {
    inner: std::cell::RefCell<TextMapCacheInner>,
}

#[derive(Default)]
struct TextMapCacheInner {
    maps: HashMap<NodeKey, std::rc::Rc<LayoutTextMap>>,
    order: std::collections::VecDeque<NodeKey>,
}

/// Enough for a page's blocks (a highlight may cross a few) and for the same
/// block's consecutive line entries during layout, without holding every
/// block's character map of a big chunk resident.
const TEXT_MAP_CACHE_LIMIT: usize = 64;

impl TextMapCache {
    fn map_for<D: DomRead>(&self, doc: &D, block: NodeKey) -> Option<std::rc::Rc<LayoutTextMap>> {
        if let Some(map) = self.inner.borrow().maps.get(&block) {
            return Some(map.clone());
        }
        let layout = doc.node(block).text_layout()?;
        let map = std::rc::Rc::new(LayoutTextMap::new(doc, layout)?);
        let mut inner = self.inner.borrow_mut();
        if inner.maps.len() >= TEXT_MAP_CACHE_LIMIT
            && let Some(oldest) = inner.order.pop_front()
        {
            inner.maps.remove(&oldest);
        }
        inner.order.push_back(block);
        inner.maps.insert(block, map.clone());
        Some(map)
    }
}

/// Block and layout byte offset of a source position. This is the page table
/// key: both sides come from the same `LayoutTextMap`, so they always agree.
pub(crate) fn block_and_layout_offset<D: DomRead>(
    doc: &D,
    cache: &TextMapCache,
    position: &TextPosition,
) -> Option<(NodeKey, usize)> {
    let text_id = resolve_text_position(doc, position).ok()?;
    let text = doc.node(text_id);
    let block = text.inline_root()?;
    let map = cache.map_for(doc, block.key())?;
    let offset = map.layout_offset(text_id, position.codepoint_offset)?;
    Some((block.key(), offset))
}

/// Layout byte offset of a source position inside `block`, or `None` when the
/// position belongs to another block.
pub(crate) fn layout_offset_in_block<D: DomRead>(
    doc: &D,
    cache: &TextMapCache,
    block: NodeKey,
    position: &TextPosition,
) -> Option<usize> {
    block_and_layout_offset(doc, cache, position)
        .and_then(|(block_id, offset)| (block_id == block).then_some(offset))
}

pub(crate) fn position_for_layout_offset<D: DomRead>(
    doc: &D,
    cache: &TextMapCache,
    block: NodeKey,
    byte_offset: usize,
) -> Option<TextPosition> {
    let map = cache.map_for(doc, block)?;
    let (text_id, codepoint_offset) = map.position_at(byte_offset)?;
    position_for_text_node(doc, text_id, codepoint_offset).ok()
}

pub(crate) fn position_after_layout_offset<D: DomRead>(
    doc: &D,
    cache: &TextMapCache,
    block: NodeKey,
    byte_offset: usize,
) -> Option<TextPosition> {
    let map = cache.map_for(doc, block)?;
    let (text_id, codepoint_offset) = map.position_after(byte_offset)?;
    position_for_text_node(doc, text_id, codepoint_offset).ok()
}

pub(crate) fn position_for_line_offset<D: DomRead>(
    doc: &D,
    cache: &TextMapCache,
    line: &LineBox,
    byte_offset: usize,
) -> Result<TextPosition> {
    let layout = doc
        .node(line.node_id)
        .text_layout()
        .context("line has no inline layout")?;
    let target = line
        .text_start
        .saturating_add(byte_offset)
        .min(layout.text.len());
    let target = floor_char_boundary(&layout.text, target);
    let map = cache
        .map_for(doc, line.node_id)
        .context("line block has no layout map")?;
    let (text_id, codepoint_offset) = map
        .position_at(target)
        .with_context(|| format!("line offset {target} has no source character"))?;
    position_for_text_node(doc, text_id, codepoint_offset)
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Walks the text nodes owned by one brush element in document order, matching
/// the runs parley produced for that element.
struct RunTextCursor {
    nodes: Vec<(NodeKey, Vec<char>)>,
    node_index: usize,
    char_index: usize,
}

impl RunTextCursor {
    fn new<D: DomRead>(doc: &D, element: NodeKey, brushes: &HashSet<NodeKey>) -> Self {
        let mut ids = Vec::new();
        collect_owned_text_nodes(doc.node(element), false, brushes, &mut ids);
        let nodes = ids
            .into_iter()
            .filter_map(|id| {
                let content = doc.node(id).text()?.chars().collect::<Vec<_>>();
                Some((id, content))
            })
            .collect();
        Self {
            nodes,
            node_index: 0,
            char_index: 0,
        }
    }

    fn position(&self) -> Option<(NodeKey, u32)> {
        let (node_id, chars) = self.nodes.get(self.node_index)?;
        Some((*node_id, self.char_index.min(chars.len()) as u32))
    }

    /// Maps each char of `text` to the source character it came from. Chars the
    /// layout added, or transformed beyond recognition, become `None`; they do
    /// not consume source text.
    fn align(&mut self, text: &str) -> Vec<Option<(NodeKey, u32)>> {
        if text == "\n" {
            // A `<br>` run: it consumes no character of the surrounding node.
            return vec![self.position()];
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
                    out.push(Some((*node_id, self.char_index as u32)));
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
                out.push(Some((*node_id, self.char_index as u32)));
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
fn collect_owned_text_nodes<'a, N: DomNode<'a>>(
    node: N,
    nested: bool,
    brushes: &HashSet<NodeKey>,
    out: &mut Vec<NodeKey>,
) {
    for child in node.children() {
        if child.is_text_node() {
            if !nested {
                out.push(child.key());
            }
        } else if child.is_element() {
            collect_owned_text_nodes(
                child,
                nested || brushes.contains(&child.key()),
                brushes,
                out,
            );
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

fn nearest_real_element<D: DomRead>(doc: &D, node: NodeKey) -> Option<NodeKey> {
    let mut current = Some(doc.node(node));
    while let Some(node) = current {
        if node.is_element() && !node.is_anonymous() {
            return Some(node.key());
        }
        current = node.parent();
    }
    None
}

pub(crate) fn position_for_text_node<D: DomRead>(
    doc: &D,
    target: NodeKey,
    codepoint_offset: u32,
) -> Result<TextPosition> {
    // Positions must name a valid offset inside the node: a position at the
    // end of a block resolves to one past its last character, and an
    // out-of-range offset makes the range unusable for boxes and selections.
    let codepoint_offset = doc
        .node(target)
        .text()
        .map(|text| text.chars().count() as u32)
        .map_or(codepoint_offset, |length| codepoint_offset.min(length));
    let body = find_body_id(doc).context("document has no body element")?;
    let spine_root = find_spine_ancestor_id(doc, target, body).unwrap_or(body);
    let spine_index = if spine_root == body {
        1
    } else {
        spine_index_for_node(doc.node(spine_root)).unwrap_or(1)
    };

    let path = path_to_node(doc, target, spine_root)?;
    let text_index = text_index_for_node(doc, target);
    Ok(TextPosition {
        spine_index,
        path,
        text_index,
        codepoint_offset,
        element: false,
    })
}

/// XPointer path of `target` below `spine_root`.
fn path_to_node<D: DomRead>(
    doc: &D,
    target: NodeKey,
    spine_root: NodeKey,
) -> Result<Vec<PathSegment>> {
    let mut path = Vec::new();
    let mut current = target;
    while current != spine_root {
        let node = doc.node(current);
        let Some(parent) = node.parent() else {
            break;
        };
        if let Some(tag) = element_tag(node)
            && !node.is_anonymous()
        {
            let index = element_child_index(parent, &tag, current)?;
            path.push(PathSegment { tag, index });
        }
        current = parent.key();
    }
    path.reverse();
    Ok(path)
}

/// A position for a page that carries no text: the element that starts it.
///
/// Crengine points at the element in that case (`…/body/div[3]/img`), which is
/// what makes `getXPointer`, bookmarks and the last-read position work on a
/// picture page.
fn element_position_for_page<D: DomRead>(
    doc: &D,
    windows: &[PageWindow],
    page: usize,
) -> Result<TextPosition> {
    let index = page.checked_sub(1).context("page numbers are 1-based")?;
    let window = *windows
        .get(index)
        .with_context(|| format!("page {page} is outside 1..={}", windows.len()))?;

    // The deepest element whose box starts on this page (an `<img>` rather than
    // the `<html>` that also starts there), else the last one overlapping it.
    let mut on_page: Option<(f32, NodeKey)> = None;
    let mut overlapping: Option<NodeKey> = None;
    collect_element_boxes(doc, doc.root(), &mut |key, top, bottom| {
        if bottom <= window.own_top || top >= window.own_bottom {
            return;
        }
        if window.starts_at(top) {
            // Later elements win ties: document order puts a child after its
            // parent, so the innermost box that starts here is kept.
            match on_page {
                Some((best_top, _)) if top < best_top - 0.5 => {}
                _ => on_page = Some((top, key)),
            }
        } else {
            overlapping = Some(key);
        }
    });
    let element = on_page
        .map(|(_, key)| key)
        .or(overlapping)
        .context("page has no element that can produce an XPointer")?;

    let body = find_body_id(doc).context("document has no body element")?;
    let spine_root = find_spine_ancestor_id(doc, element, body).unwrap_or(body);
    let spine_index = if spine_root == body {
        1
    } else {
        spine_index_for_node(doc.node(spine_root)).unwrap_or(1)
    };
    Ok(TextPosition {
        spine_index,
        path: path_to_node(doc, element, spine_root)?,
        text_index: None,
        codepoint_offset: 0,
        element: true,
    })
}

/// Calls `visit` with every laid-out element box, in document order.
fn collect_element_boxes<'d, D: DomRead>(
    doc: &'d D,
    node: D::Node<'d>,
    visit: &mut impl FnMut(NodeKey, f32, f32),
) {
    if node.is_element()
        && !node.is_anonymous()
        && let Some(rect) = doc.client_rect(node.key())
    {
        let top = rect.y as f32;
        visit(node.key(), top, top + rect.height as f32);
    }
    for child in node.children() {
        collect_element_boxes(doc, child, visit);
    }
}

/// 1-based index of a text node among its parent's text children, when the
/// parent has more than one (crengine's `/text()[k]`).
fn text_index_for_node<D: DomRead>(doc: &D, node_id: NodeKey) -> Option<u32> {
    let node = doc.node(node_id);
    if !node.is_text_node() {
        return None;
    }
    let parent = node.parent()?;
    let mut index = 0u32;
    let mut total = 0u32;
    for child in parent.children() {
        if child.is_text_node() {
            total += 1;
            if child.key() == node_id {
                index = total;
            }
        }
    }
    (total > 1).then_some(index)
}

/// Document order of two source positions.
///
/// `TextPosition`'s `Ord` compares path segments by tag, so a child span
/// (`span[2]`) sorts after its parent's direct text (`p` -> `text()`), even
/// though the span's text comes first in the document. Resolving both
/// positions to their text nodes and comparing node ids (which increase in
/// document order) gives the order crengine's `ldomXPointer::compare` uses.
pub(crate) fn compare_text_positions<D: DomRead>(
    doc: &D,
    left: &TextPosition,
    right: &TextPosition,
) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let left_id = resolve_any_position(doc, left).ok()?;
    let right_id = resolve_any_position(doc, right).ok()?;
    Some(match left_id.cmp(&right_id) {
        // An element position has no character offset to break a tie with.
        Ordering::Equal if left.element || right.element => Ordering::Equal,
        Ordering::Equal => left.codepoint_offset.cmp(&right.codepoint_offset),
        order => order,
    })
}

/// The node a position names: the element itself, or its text node.
fn resolve_any_position<D: DomRead>(doc: &D, position: &TextPosition) -> Result<NodeKey> {
    if position.element {
        resolve_element_position(doc, position)
    } else {
        resolve_text_position(doc, position)
    }
}

pub(crate) fn resolve_text_position<D: DomRead>(
    doc: &D,
    position: &TextPosition,
) -> Result<NodeKey> {
    let current_id = resolve_element_position(doc, position)?;
    let current = doc.node(current_id);
    if let Some(wanted) = position.text_index {
        let mut seen = 0u32;
        for child in current.children() {
            if child.is_text_node() {
                seen += 1;
                if seen == wanted {
                    return Ok(child.key());
                }
            }
        }
    }
    // `/text()` in crengine selects a direct text child of the element, not
    // the first text node anywhere below it (3.epub's drop cap: the direct
    // text of the paragraph starts after a float span, and picking the first
    // descendant text node returned the drop cap letter instead).
    first_direct_text_node(current, false)
        .or_else(|| first_direct_text_node(current, true))
        .or_else(|| first_text_node(current, false))
        .or_else(|| first_text_node(current, true))
        .or(Some(current_id))
        .context("XPointer target element has no text node")
}

fn first_direct_text_node<'a, N: DomNode<'a>>(node: N, allow_whitespace: bool) -> Option<NodeKey> {
    node.children()
        .find(|child| child.is_text_node() && text_content_ok(*child, allow_whitespace))
        .map(|child| child.key())
}

pub(crate) fn resolve_element_position<D: DomRead>(
    doc: &D,
    position: &TextPosition,
) -> Result<NodeKey> {
    let body = find_body_id(doc).context("document has no body element")?;
    let section = find_spine_section_id(doc, body, position.spine_index);

    let mut current = match (position.spine_index, section) {
        (1, Some(section)) => section,
        (1, None) => body,
        (_, Some(section)) => section,
        (_, None) => bail!(
            "XPointer DocFragment[{}] was not found in the rendered document",
            position.spine_index
        ),
    };

    for segment in &position.path {
        current = find_element_child_id(doc.node(current), &segment.tag, segment.index)?;
    }

    Ok(current)
}

fn find_body_id<D: DomRead>(doc: &D) -> Option<NodeKey> {
    fn walk<'d, D: DomRead>(node: D::Node<'d>) -> Option<NodeKey> {
        if node.is_tag(Tag::Body) {
            return Some(node.key());
        }
        for child in node.children() {
            if let Some(found) = walk::<D>(child) {
                return Some(found);
            }
        }
        None
    }
    walk::<D>(doc.root())
}

fn find_spine_ancestor_id<D: DomRead>(doc: &D, target: NodeKey, body: NodeKey) -> Option<NodeKey> {
    let mut current = doc.node(target);
    loop {
        let parent = current.parent()?;
        if parent.key() == body {
            return None;
        }
        if spine_index_for_node(parent).is_some() {
            return Some(parent.key());
        }
        current = parent;
    }
}

fn find_spine_section_id<D: DomRead>(doc: &D, body: NodeKey, spine_index: u32) -> Option<NodeKey> {
    find_spine_section_under(doc.node(body), spine_index)
}

fn find_spine_section_under<'a, N: DomNode<'a>>(node: N, spine_index: u32) -> Option<NodeKey> {
    if spine_index_for_node(node).is_some_and(|index| index == spine_index) {
        return Some(node.key());
    }
    for child in node.children() {
        if let Some(id) = find_spine_section_under(child, spine_index) {
            return Some(id);
        }
    }
    None
}

fn find_element_child_id<'a, N: DomNode<'a>>(
    parent: N,
    tag: &str,
    wanted_index: u32,
) -> Result<NodeKey> {
    let mut index = 0;
    for child in parent.children() {
        if let Some(child_tag) = element_tag(child)
            && child_tag == tag
        {
            index += 1;
            if index == wanted_index {
                return Ok(child.key());
            }
        }
    }
    bail!("XPointer path element {tag}[{wanted_index}] was not found in the rendered document")
}

fn element_child_index<'a, N: DomNode<'a>>(parent: N, tag: &str, target: NodeKey) -> Result<u32> {
    let mut index = 0;
    for child in parent.children() {
        if let Some(child_tag) = element_tag(child)
            && child_tag == tag
        {
            index += 1;
            if child.key() == target {
                return Ok(index);
            }
        }
    }
    bail!("XPointer path element {tag} child index could not be found")
}

fn first_text_node<'a, N: DomNode<'a>>(node: N, allow_whitespace: bool) -> Option<NodeKey> {
    if node.is_text_node() && text_content_ok(node, allow_whitespace) {
        return Some(node.key());
    }
    for child in node.children() {
        if let Some(id) = first_text_node(child, allow_whitespace) {
            return Some(id);
        }
    }
    None
}

fn text_content_ok<'a, N: DomNode<'a>>(node: N, allow_whitespace: bool) -> bool {
    node.text()
        .is_some_and(|text| allow_whitespace || !text.trim().is_empty())
}

fn element_tag<'a, N: DomNode<'a>>(node: N) -> Option<String> {
    node.tag_name().map(str::to_string)
}

fn element_ancestor_id<D: DomRead>(doc: &D, node: NodeKey) -> Option<NodeKey> {
    let mut current = doc.node(node);
    loop {
        if current.is_element() {
            return Some(current.key());
        }
        current = current.parent()?;
    }
}

fn spine_index_for_node<'a, N: DomNode<'a>>(node: N) -> Option<u32> {
    node.attr(AttrName::DataSpineIndex)
        .and_then(|value| value.parse::<u32>().ok())
        .map(|value| value + 1)
}

fn page_for_element<D: DomRead>(
    doc: &D,
    element: NodeKey,
    windows: &[PageWindow],
) -> Result<usize> {
    // An empty anchor (`<a id="…"></a>`) has no box; the page it means is the
    // one that holds the content following it.
    let top = match doc.client_rect(element) {
        Some(rect) => rect.y as f32,
        None => first_rect_after(doc, element).context("XPointer target has no layout rect")?,
    };
    Ok(page_containing(windows, top))
}

/// Y of the first laid-out element after `target` in document order.
fn first_rect_after<D: DomRead>(doc: &D, target: NodeKey) -> Option<f32> {
    fn walk<'d, D: DomRead>(
        doc: &'d D,
        node: D::Node<'d>,
        target: NodeKey,
        seen: &mut bool,
    ) -> Option<f32> {
        if node.key() == target {
            *seen = true;
        } else if *seen
            && node.is_element()
            && let Some(rect) = doc.client_rect(node.key())
            && rect.width > 0.0
        {
            return Some(rect.y as f32);
        }
        for child in node.children() {
            if let Some(top) = walk(doc, child, target, seen) {
                return Some(top);
            }
        }
        None
    }
    let mut seen = false;
    walk(doc, doc.root(), target, &mut seen)
}

fn page_for_text_position<D: DomRead>(
    doc: &D,
    lines: &[LineBox],
    layout_maps: &TextMapCache,
    position: &TextPosition,
    windows: &[PageWindow],
) -> Result<usize> {
    // The position's own line is the only honest anchor. The element that
    // holds a paragraph spanning several pages starts on an earlier page, so
    // its box cannot say where inside the paragraph the position is - using
    // it sent every XPointer inside such a paragraph to the page the
    // paragraph started on.
    if let Some((block, offset)) = block_and_layout_offset(doc, layout_maps, position)
        && let Some(line) = line_for_layout_offset(lines, block, offset)
    {
        return Ok(page_containing(windows, line.top));
    }
    // The text never entered a line layout (hidden text, or a node outside
    // the laid-out chunk): fall back to its nearest element's box.
    let text_id = resolve_text_position(doc, position)?;
    let element =
        element_ancestor_id(doc, text_id).context("XPointer target is not inside an element")?;
    let rect = doc
        .client_rect(element)
        .context("XPointer target has no layout rect")?;
    Ok(page_containing(windows, rect.y as f32))
}

/// The line that holds layout byte `offset` of `block`: the last line of the
/// block that starts at or before it (a line runs to the next line's start).
fn line_for_layout_offset(lines: &[LineBox], block: NodeKey, offset: usize) -> Option<&LineBox> {
    lines
        .iter()
        .rev()
        .find(|line| line.node_id == block && line.text_start <= offset)
}

pub(crate) fn rendered_text_nodes<D: DomRead>(
    doc: &D,
    lines: &[LineBox],
) -> std::collections::HashSet<NodeKey> {
    let mut seen = std::collections::HashSet::new();
    let mut rendered = std::collections::HashSet::new();
    for line in lines {
        if !seen.insert(line.node_id) {
            continue;
        }
        let Some(layout) = doc.node(line.node_id).text_layout() else {
            continue;
        };
        if let Some(map) = crate::reading::xpointer::LayoutTextMap::new(doc, layout) {
            rendered.extend(map.source_nodes());
        }
    }
    rendered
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

//! Helpers that read geometry and identity from a laid-out chunk's DOM.
//!
//! Layout, rendering, navigation and snapshots all need the same answers to
//! small questions (which text nodes were rendered, where a line's source
//! element is, which box belongs to a page). They live here so the crate
//! facade does not have to own DOM walking code or re-export it under many
//! names; callers import the helpers from this module.
//!
//! Every function takes the document through the read-only port
//! (`DomRead`/`DomNode`), not Blitz's node type: the engine seam plan's Phase 2.

use std::collections::HashMap;

use crate::engine::{AttrName, DomNode, DomRead, Tag};
use percent_encoding::percent_decode_str;

use crate::{
    ContentBox, LineBox, NodeKey, SnapshotLine, TocAnchorId, normalize_path,
    pagination::windows::PageWindow,
};

/// Turns the line boxes of a laid-out chunk into page box snapshots.
pub(crate) fn selection_box_span(line: &LineBox) -> (f32, f32) {
    (line.select_top, line.select_bottom)
}

pub(crate) fn snapshot_page_boxes<D: DomRead>(
    doc: &D,
    lines: &[LineBox],
    window: &PageWindow,
    line_base: usize,
) -> Vec<SnapshotLine> {
    let window_top = window.paint_top;
    let window_bottom = window.paint_bottom;
    let mut boxes = Vec::new();
    for (local_line, line) in lines.iter().enumerate() {
        if !window.owns_top(line.top) {
            continue;
        }
        let Some(text) = line_text_from_root(doc, line) else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }

        let (raw_top, raw_bottom) = if line.math {
            (line.box_top, line.box_bottom)
        } else {
            selection_box_span(line)
        };
        let box_top = raw_top.max(window_top);
        let box_bottom = raw_bottom.min(window_bottom);
        let top = line.top.max(window_top);
        let bottom = line.bottom.min(window_bottom);
        let (box_top, box_bottom) = if box_bottom > box_top {
            (box_top, box_bottom)
        } else {
            (top, bottom)
        };

        boxes.push(SnapshotLine {
            text,
            x: line.left,
            y: box_top - window.origin,
            width: (line.right - line.left).max(0.0),
            height: box_bottom - box_top,
            global_line: line_base + local_line,
            line_top: line.sort_top,
            math: line.math,
        });
    }
    boxes
}

pub(crate) fn line_text_from_root<D: DomRead>(doc: &D, line: &LineBox) -> Option<String> {
    doc.node(line.node_id)
        .inline_text()?
        .get(line.text_start..line.text_end)
        .map(str::to_string)
}

/// The `id` of an element as an owned string.
fn element_id<'a, N: DomNode<'a>>(node: N) -> Option<String> {
    node.attr(AttrName::Id).map(str::to_string)
}

/// Collects the anchors of a chunk: resource starts, `id`s and `name`s.
pub(crate) fn collect_anchor_maps<D: DomRead>(
    doc: &D,
) -> HashMap<(String, Option<String>), NodeKey> {
    let mut ids = Vec::new();
    collect_toc_anchors(doc.root(), None, &mut ids);
    let mut anchors = HashMap::new();
    for anchor in ids {
        anchors
            .entry((anchor.resource, anchor.fragment))
            .or_insert(anchor.node_id);
    }
    anchors
}

pub(crate) fn collect_toc_anchors<'a, N: DomNode<'a>>(
    node: N,
    current_resource: Option<String>,
    out: &mut Vec<TocAnchorId>,
) {
    let mut resource = current_resource;

    if let Some(href) = node.attr(AttrName::DataSpineHref) {
        let href = normalize_path(&percent_decode_str(href).decode_utf8_lossy());
        out.push(TocAnchorId {
            resource: href.clone(),
            fragment: None,
            node_id: node.key(),
        });
        resource = Some(href);
    }

    let resource = resource.as_deref().unwrap_or_default();
    if let Some(id) = element_id(node) {
        out.push(TocAnchorId {
            resource: resource.to_string(),
            fragment: Some(id),
            node_id: node.key(),
        });
    }
    if let Some(name) = node.attr(AttrName::Name) {
        out.push(TocAnchorId {
            resource: resource.to_string(),
            fragment: Some(name.to_string()),
            node_id: node.key(),
        });
    }

    let inherited_resource = (!resource.is_empty()).then(|| resource.to_string());
    for child in node.children() {
        collect_toc_anchors(child, inherited_resource.clone(), out);
    }
}

/// Maps every rendered line to the reading flow its spine section belongs to.
pub(crate) fn collect_line_flows<'a, N: DomNode<'a>>(
    node: N,
    current_flow: i64,
    max_flow: &mut i64,
    line_indices: &HashMap<NodeKey, Vec<usize>>,
    line_flows: &mut Vec<i64>,
) {
    let local_flow = if node
        .attr(AttrName::DataSpineNonlinear)
        .is_some_and(|value| value == "1")
    {
        *max_flow += 1;
        *max_flow
    } else {
        current_flow
    };
    if let Some(indices) = line_indices.get(&node.key()) {
        for index in indices {
            if *index < line_flows.len() {
                line_flows[*index] = local_flow;
            }
        }
    }
    for child in node.children() {
        collect_line_flows(child, local_flow, max_flow, line_indices, line_flows);
    }
}

/// Whether any line owned by a page carries non-whitespace text.
pub(crate) fn first_non_blank_line_flow(
    lines: &[LineBox],
    line_has_text: &[bool],
    window: &PageWindow,
    line_flows: &[i64],
    previous_page_flow: i64,
) -> i64 {
    for (local_line, (line, has_text)) in lines.iter().zip(line_has_text).enumerate() {
        if !window.owns_top(line.top) {
            continue;
        }
        if *has_text {
            return line_flows
                .get(local_line)
                .copied()
                .unwrap_or(previous_page_flow);
        }
    }
    previous_page_flow
}

/// Rects of the generated math spans, with a flag for block-level formulas.
pub(crate) fn collect_math_boxes<D: DomRead>(doc: &D) -> Vec<(f32, f32, bool)> {
    let mut boxes = Vec::new();
    collect_math_boxes_into(doc, doc.root(), &mut boxes);
    boxes.sort_by(|left, right| left.0.total_cmp(&right.0));
    boxes
}

pub(crate) fn collect_math_boxes_into<'d, D: DomRead>(
    doc: &'d D,
    node: D::Node<'d>,
    out: &mut Vec<(f32, f32, bool)>,
) {
    if node
        .attr(AttrName::Class)
        .is_some_and(|class| class.split_whitespace().any(|name| name == "cre-math"))
        && node.is_tag(Tag::Span)
        && let Some(rect) = doc.client_rect(node.key())
        && rect.height > 0.0
    {
        let display = node.attr(AttrName::DataDisplay) == Some("block");
        out.push((rect.y as f32, (rect.y + rect.height) as f32, display));
        return;
    }
    for child in node.children() {
        collect_math_boxes_into(doc, child, out);
    }
}

/// Grows lines so they cover the formulas drawn on them.
pub(crate) fn extend_lines_for_math(lines: &mut [LineBox], math: &[(f32, f32, bool)]) {
    for (top, bottom, _) in math {
        for line in lines.iter_mut() {
            if line.top < *bottom && line.bottom > *top {
                line.top = line.top.min(*top);
                line.visual_top = line.visual_top.min(*top);
                line.bottom = line.bottom.max(*bottom);
            }
        }
    }
}

/// True for elements whose box is replaced by outside content: an image, an
/// inline SVG, a video.
pub(crate) fn is_replaced_element<'a, N: DomNode<'a>>(node: N) -> bool {
    [
        Tag::Img,
        Tag::Svg,
        Tag::Video,
        Tag::Canvas,
        Tag::Object,
        Tag::Embed,
    ]
    .into_iter()
    .any(|tag| node.is_tag(tag))
}

/// Collects the absolute rects of replaced elements (images and friends).
pub(crate) fn collect_content_boxes<D: DomRead>(doc: &D) -> Vec<ContentBox> {
    let mut boxes = Vec::new();
    collect_content_boxes_into(doc, doc.root(), &mut boxes);
    boxes.sort_by(|left, right| left.top.total_cmp(&right.top));
    boxes
}

pub(crate) fn collect_content_boxes_into<'d, D: DomRead>(
    doc: &'d D,
    node: D::Node<'d>,
    out: &mut Vec<ContentBox>,
) {
    if is_replaced_element(node) {
        let rects = doc.client_rects(node.key());
        let mut pushed = false;
        for rect in &rects {
            if rect.height > 0.0 {
                out.push(ContentBox {
                    top: rect.y as f32,
                    bottom: (rect.y + rect.height) as f32,
                });
                pushed = true;
            }
        }
        if !pushed
            && let Some(rect) = doc.client_rect(node.key())
            && rect.height > 0.0
        {
            out.push(ContentBox {
                top: rect.y as f32,
                bottom: (rect.y + rect.height) as f32,
            });
        }
        return;
    }
    for child in node.children() {
        collect_content_boxes_into(doc, child, out);
    }
}

/// Fills `out` with the chunk's `<img>` elements, in document order.
pub(crate) fn collect_image_nodes<D: DomRead>(doc: &D, out: &mut Vec<NodeKey>) {
    collect_image_nodes_into(doc.root(), out);
}

fn collect_image_nodes_into<'a, N: DomNode<'a>>(node: N, out: &mut Vec<NodeKey>) {
    if node.is_tag(Tag::Img) {
        out.push(node.key());
    }
    for child in node.children() {
        collect_image_nodes_into(child, out);
    }
}

/// Which images a page carries at a point, returning their resource keys.
pub(crate) fn find_image_keys_at<D: DomRead>(
    doc: &D,
    image_nodes: &[NodeKey],
    page_bottom: f32,
    x: f32,
    y: f32,
    base_url: &str,
) -> Vec<String> {
    for &key in image_nodes {
        let node = doc.node(key);
        let mut rects = doc.client_rects(key);
        if rects.is_empty()
            && let Some(rect) = doc.client_rect(key)
        {
            rects.push(rect);
        }
        let hit = rects.iter().any(|rect| {
            let local_top = rect.y as f32;
            let visible_top = local_top.max(0.0);
            let visible_bottom = (local_top + rect.height as f32).min(page_bottom);
            visible_bottom > visible_top
                && x >= rect.x as f32
                && x <= (rect.x + rect.width) as f32
                && y >= visible_top
                && y <= visible_bottom
        });
        if hit && let Some(src) = node.attr(AttrName::Src) {
            return image_key_candidates(src, base_url);
        }
    }
    Vec::new()
}

/// Every key a `<img src>` may name, most specific first.
pub(crate) fn image_key_candidates(src: &str, base_url: &str) -> Vec<String> {
    let src = src.trim();
    let mut keys = Vec::new();
    if let Some(relative) = src.strip_prefix("cre://book/") {
        keys.push(normalize_path(
            &percent_decode_str(relative).decode_utf8_lossy(),
        ));
    } else if src.contains("://") {
        let (key, _) = crate::href_key(src);
        keys.push(key.strip_prefix("binary/").unwrap_or(&key).to_string());
    } else {
        keys.push(normalize_path(src));
        let resolved = if src.starts_with('/') {
            format!("{}{}", base_url.trim_end_matches('/'), src)
        } else {
            format!("{base_url}{src}")
        };
        let (key, _) = crate::href_key(&resolved);
        let key = key.strip_prefix("binary/").unwrap_or(&key).to_string();
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// Whether a line carries non-whitespace text.
pub(crate) fn line_has_text<D: DomRead>(doc: &D, line: &LineBox) -> bool {
    let Some(text) = doc.node(line.node_id).inline_text() else {
        return false;
    };
    text.get(line.text_start..line.text_end)
        .is_some_and(|text| !text.trim().is_empty())
}

/// Nearest common ancestor of two nodes, for a range that spans elements.
pub(crate) fn common_ancestor<D: DomRead>(
    doc: &D,
    left: NodeKey,
    right: NodeKey,
) -> Option<NodeKey> {
    let mut ancestors = std::collections::HashSet::new();
    let mut current = Some(doc.node(left));
    while let Some(node) = current {
        ancestors.insert(node.key());
        current = node.parent();
    }
    let mut current = Some(doc.node(right));
    while let Some(node) = current {
        if ancestors.contains(&node.key()) {
            return Some(node.key());
        }
        current = node.parent();
    }
    None
}

/// Nearest ancestor element and its `href`, for link hit testing.
pub(crate) fn nearest_link<D: DomRead>(doc: &D, start: NodeKey) -> Option<String> {
    let mut current = Some(doc.node(start));
    while let Some(node) = current {
        if node.is_tag(Tag::A) {
            return node.attr(AttrName::Href).map(str::to_string);
        }
        current = node.parent();
    }
    None
}

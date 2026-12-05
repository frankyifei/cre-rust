//! Helpers that read geometry and identity from a laid-out Blitz DOM.
//!
//! Layout, rendering, navigation and snapshots all need the same answers to
//! small questions (which text nodes were rendered, where a line's source
//! element is, which box belongs to a page). They live here so the crate
//! facade does not have to own DOM walking code or re-export it under many
//! names; callers import the helpers from this module.

use std::collections::HashMap;

use blitz_dom::{Node, NodeId};
use blitz_html::HtmlDocument;
use percent_encoding::percent_decode_str;

use crate::{ContentBox, LineBox, PageWindow, SnapshotLine, TocAnchorId, normalize_path};

/// Turns the line boxes of a laid-out chunk into page box snapshots.
pub(crate) fn snapshot_page_boxes(
    root: &Node,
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
        let Some(text) = line_text_from_root(root, line) else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }

        let (raw_top, raw_bottom) = if line.math {
            (line.box_top, line.box_bottom)
        } else {
            crate::selection_box_span(line)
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

pub(crate) fn line_text_from_root(root: &Node, line: &LineBox) -> Option<String> {
    let node = root.with(line.node_id);
    let inline_layout = node.element_data()?.inline_layout_data.as_ref()?;
    inline_layout
        .text
        .get(line.text_start..line.text_end)
        .map(str::to_string)
}

/// Attribute value of an element, by local name.
pub(crate) fn node_attr<'a>(node: &'a Node, name: &str) -> Option<&'a str> {
    node.attrs()?.iter().find_map(|attr| {
        let local: &str = attr.name.local.as_ref();
        (local == name).then_some(attr.value.as_str())
    })
}

/// The `id` of an element as an owned string.
pub(crate) fn element_id(node: &Node) -> Option<String> {
    node.element_data()
        .and_then(|element| element.id.as_ref())
        .map(|id| id.to_string())
}

/// Collects the anchors of a chunk: resource starts, `id`s and `name`s.
pub(crate) fn collect_anchor_maps(root: &Node) -> HashMap<(String, Option<String>), NodeId> {
    let mut ids = Vec::new();
    collect_toc_anchors(root, None, &mut ids);
    let mut anchors = HashMap::new();
    for anchor in ids {
        anchors
            .entry((anchor.resource, anchor.fragment))
            .or_insert(anchor.node_id);
    }
    anchors
}

pub(crate) fn collect_toc_anchors(
    node: &Node,
    current_resource: Option<String>,
    out: &mut Vec<TocAnchorId>,
) {
    let mut resource = current_resource;

    if let Some(href) = node_attr(node, "data-spine-href") {
        let href = normalize_path(&percent_decode_str(href).decode_utf8_lossy());
        out.push(TocAnchorId {
            resource: href.clone(),
            fragment: None,
            node_id: node.id,
        });
        resource = Some(href);
    }

    let resource = resource.as_deref().unwrap_or_default();
    if let Some(id) = element_id(node) {
        out.push(TocAnchorId {
            resource: resource.to_string(),
            fragment: Some(id.to_string()),
            node_id: node.id,
        });
    }
    if let Some(name) = node_attr(node, "name") {
        out.push(TocAnchorId {
            resource: resource.to_string(),
            fragment: Some(name.to_string()),
            node_id: node.id,
        });
    }

    let inherited_resource = (!resource.is_empty()).then(|| resource.to_string());
    for child in node.children.iter() {
        collect_toc_anchors(node.with(*child), inherited_resource.clone(), out);
    }
}

/// Maps every rendered line to the reading flow its spine section belongs to.
pub(crate) fn collect_line_flows(
    node: &Node,
    current_flow: i64,
    max_flow: &mut i64,
    line_indices: &HashMap<NodeId, Vec<usize>>,
    line_flows: &mut Vec<i64>,
) {
    let local_flow = if node_attr(node, "data-spine-nonlinear").is_some_and(|value| value == "1") {
        *max_flow += 1;
        *max_flow
    } else {
        current_flow
    };
    if let Some(indices) = line_indices.get(&node.id) {
        for index in indices {
            if *index < line_flows.len() {
                line_flows[*index] = local_flow;
            }
        }
    }
    for child in &node.children {
        collect_line_flows(
            node.with(*child),
            local_flow,
            max_flow,
            line_indices,
            line_flows,
        );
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
pub(crate) fn collect_math_boxes(doc: &HtmlDocument, root: &Node) -> Vec<(f32, f32, bool)> {
    let mut boxes = Vec::new();
    collect_math_boxes_into(doc, root, &mut boxes);
    boxes.sort_by(|left, right| left.0.total_cmp(&right.0));
    boxes
}

pub(crate) fn collect_math_boxes_into(
    doc: &HtmlDocument,
    node: &Node,
    out: &mut Vec<(f32, f32, bool)>,
) {
    if let Some(element) = node.element_data()
        && node_attr(node, "class")
            .is_some_and(|class| class.split_whitespace().any(|name| name == "cre-math"))
        && element.name.local.to_string() == "span"
        && let Some(rect) = doc.get_client_bounding_rect(node.id)
        && rect.height > 0.0
    {
        let display = node_attr(node, "data-display") == Some("block");
        out.push((rect.y as f32, (rect.y + rect.height) as f32, display));
        return;
    }
    for child in &node.children {
        collect_math_boxes_into(doc, node.with(*child), out);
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
pub(crate) fn is_replaced_element(tag: &str) -> bool {
    matches!(tag, "img" | "svg" | "video" | "canvas" | "object" | "embed")
}

/// Collects the absolute rects of replaced elements (images and friends).
pub(crate) fn collect_content_boxes(doc: &HtmlDocument, root: &Node) -> Vec<ContentBox> {
    let mut boxes = Vec::new();
    collect_content_boxes_into(doc, root, &mut boxes);
    boxes.sort_by(|left, right| left.top.total_cmp(&right.top));
    boxes
}

pub(crate) fn collect_content_boxes_into(
    doc: &HtmlDocument,
    node: &Node,
    out: &mut Vec<ContentBox>,
) {
    if let Some(element) = node.element_data() {
        let tag = element.name.local.to_string();
        if is_replaced_element(&tag) {
            let rects = doc.node_client_rects(node.id);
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
                && let Some(rect) = doc.get_client_bounding_rect(node.id)
                && rect.height > 0.0
            {
                out.push(ContentBox {
                    top: rect.y as f32,
                    bottom: (rect.y + rect.height) as f32,
                });
            }
            return;
        }
    }
    for child in &node.children {
        collect_content_boxes_into(doc, node.with(*child), out);
    }
}

/// Fills `out` with the chunk's `<img>` elements, in document order.
pub(crate) fn collect_image_nodes(node: &Node, out: &mut Vec<NodeId>) {
    if node.element_data().is_some_and(|element| {
        let local: &str = element.name.local.as_ref();
        local == "img"
    }) {
        out.push(node.id);
    }
    for child in node.children.iter() {
        collect_image_nodes(node.with(*child), out);
    }
}

/// Which images a page carries at a point, returning their resource keys.
pub(crate) fn find_image_keys_at(
    doc: &HtmlDocument,
    image_nodes: &[NodeId],
    page_bottom: f32,
    x: f32,
    y: f32,
    base_url: &str,
) -> Vec<String> {
    let root = doc.root_element();
    for &id in image_nodes {
        let node = root.with(id);
        let mut rects = doc.node_client_rects(node.id);
        if rects.is_empty() {
            rects.extend(doc.get_client_bounding_rect(node.id));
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
        if hit && let Some(src) = node_attr(node, "src") {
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

/// Y-position of the first laid-out node in document order at or after `target`.
pub(crate) fn first_rect_after(doc: &HtmlDocument, target: NodeId) -> Option<f32> {
    fn walk(doc: &HtmlDocument, node: &Node, target: NodeId, seen: &mut bool) -> Option<f32> {
        if node.id == target {
            *seen = true;
        } else if *seen
            && node.element_data().is_some()
            && let Some(rect) = doc.get_client_bounding_rect(node.id)
            && rect.width > 0.0
        {
            return Some(rect.y as f32);
        }
        for child in node.children.iter() {
            if let Some(top) = walk(doc, node.with(*child), target, seen) {
                return Some(top);
            }
        }
        None
    }
    let root = doc.root_element();
    let mut seen = false;
    walk(doc, root, target, &mut seen)
}

/// Whether a line carries non-whitespace text.
pub(crate) fn line_has_text(root: &Node, line: &LineBox) -> bool {
    let node = root.with(line.node_id);
    let Some(data) = node.element_data() else {
        return false;
    };
    let Some(inline_layout) = data.inline_layout_data.as_ref() else {
        return false;
    };
    inline_layout
        .text
        .get(line.text_start..line.text_end)
        .is_some_and(|text| !text.trim().is_empty())
}

/// The text nodes that took part in a block's inline layout.
pub(crate) fn rendered_text_nodes(
    doc: &HtmlDocument,
    lines: &[LineBox],
) -> std::collections::HashSet<NodeId> {
    let root = doc.root_element();
    let mut seen = std::collections::HashSet::new();
    let mut rendered = std::collections::HashSet::new();
    for line in lines {
        if !seen.insert(line.node_id) {
            continue;
        }
        let block = root.with(line.node_id);
        let Some(layout) = block
            .element_data()
            .and_then(|element| element.inline_layout_data.as_ref())
        else {
            continue;
        };
        if let Some(map) = crate::xpointer::LayoutTextMap::new(block, layout) {
            rendered.extend(map.source_nodes());
        }
    }
    rendered
}

/// Nearest ancestor element and its `href`, for link hit testing.
pub(crate) fn nearest_link(root: &Node, start_id: NodeId) -> Option<String> {
    let mut current = Some(start_id);
    while let Some(id) = current {
        let node = root.with(id);
        if node.element_data().is_some_and(|element| {
            let local: &str = element.name.local.as_ref();
            local == "a"
        }) {
            return node_attr(node, "href").map(str::to_string);
        }
        current = node.parent;
    }
    None
}

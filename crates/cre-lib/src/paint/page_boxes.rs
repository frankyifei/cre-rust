//! Page-box snapshots and page lookup from a laid-out chunk.

use anyhow::{Context, Result};
use blitz_dom::{Node, NodeId};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};

use crate::{
    ContentBox, LineBox, pagination::windows::PageWindow, pagination::windows::page_containing,
};

pub(crate) fn css_page_geometry(
    width: u32,
    height: u32,
    viewport_scale: f32,
    page_margin: f32,
) -> (u32, f32, f32) {
    let viewport = Viewport::new(width, height, viewport_scale, ColorScheme::Light);
    let (_css_width, css_height) = viewport.logical_size();
    let css_height = css_height.max(1.0);
    let css_margin = page_margin / viewport_scale;
    let css_height_u32 = css_height as u32;
    (css_height_u32, css_height, css_margin)
}

/// Y-position of the first laid-out node in document order at or after `target`.
fn first_rect_after(doc: &HtmlDocument, target: NodeId) -> Option<f32> {
    fn walk(doc: &HtmlDocument, node: &Node, target: NodeId, seen: &mut bool) -> Option<f32> {
        if node.id == target {
            *seen = true;
        } else if *seen
            // Only elements have layout data; text and comment nodes panic.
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

pub(crate) fn page_for_spine_node(
    doc: &HtmlDocument,
    node_id: NodeId,
    lines: &[LineBox],
    boxes: &[ContentBox],
    windows: &[PageWindow],
) -> Option<usize> {
    let rect = doc.get_client_bounding_rect(node_id)?;
    let top = rect.y as f32;
    let bottom = (rect.y + rect.height) as f32 + 1.0;
    let first_line = lines
        .iter()
        .filter(|line| line.text_end > line.text_start)
        .map(|line| line.visual_top)
        .filter(|y| *y + 1.0 >= top && *y <= bottom)
        .min_by(f32::total_cmp);
    let first_box = boxes
        .iter()
        .map(|box_| box_.top)
        .filter(|y| *y + 1.0 >= top && *y <= bottom)
        .min_by(f32::total_cmp);
    // Use the first content of the section. `top` is only a fallback for an
    // empty section: taking the minimum with it would select the section top
    // again and bring back the previous-page mapping.
    let target = match (first_line, first_box) {
        (Some(line), Some(box_)) => line.min(box_),
        (Some(line), None) => line,
        (None, Some(box_)) => box_,
        (None, None) => top,
    };
    Some(page_containing(windows, target))
}

pub(crate) fn page_for_node(
    doc: &HtmlDocument,
    node_id: NodeId,
    windows: &[PageWindow],
) -> Result<usize> {
    let top = match doc.get_client_bounding_rect(node_id) {
        Some(rect) => rect.y as f32,
        // Empty inline anchors (`<a id="fileposN"></a>`, which is what a MOBI
        // link pointing into the middle of a text run becomes) get no layout
        // box. The position they mean is the content that follows them, so use
        // the first node after it that does have a box.
        None => first_rect_after(doc, node_id).context("navigation target has no layout rect")?,
    };
    Ok(page_containing(windows, top))
}

pub(crate) fn node_attr<'a>(node: &'a Node, name: &str) -> Option<&'a str> {
    node.attrs()?.iter().find_map(|attr| {
        let local: &str = attr.name.local.as_ref();
        (local == name).then_some(attr.value.as_str())
    })
}

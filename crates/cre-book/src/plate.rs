//! Page-sized picture plates: the resource-writing half of image fitting.
//!
//! Split out of `images` so that `images` depends on `resources` only and
//! `resources` can ask the image estimator without a cycle. This is the
//! one-way `images -> resources -> plate` leaf: neither dependency calls
//! back into this module.

use std::collections::HashMap;
use std::sync::Arc;

use crate::html::normalize_path;
use crate::images::PageFitImage;
use crate::images::{
    data_uri_bytes, image_dimensions, page_fit_svg, picture_only_body, section_anchor_ids,
};
use crate::resources::ResourceSource;

/// Turns a book's picture-only parts into page-sized plates that point at the
/// image instead of inlining it.
///
/// This is the counterpart of `cre_epub::enable_page_fit` and works
/// for any source that can answer `get(key)` — a PalmDB resource map, a
/// standalone document's directory, or a `data:` picture already in the markup.
/// A part that is one picture gets a `cre-page-fit-N` wrapper (written into the
/// source's generated table), and its content becomes a single
/// `<img src="cre-page-fit-N">`, so layout sees a page-sized box and painting
/// reads the original bytes through the same table.
pub fn normalize_page_images(
    body: String,
    resources: &ResourceSource,
    available: (f32, f32),
    page_fit: &mut HashMap<String, PageFitImage>,
) -> String {
    let (width, height) = (available.0.max(1.0).round(), available.1.max(1.0).round());
    let closing = "</section>";
    let lower = body.to_ascii_lowercase();
    let mut out = String::with_capacity(body.len());
    let mut cursor = 0usize;
    let mut scan = 0usize;
    let mut counter = 0usize;
    while let Some(pos) = lower[scan..].find("<section") {
        let start = scan + pos;
        let Some(open_end) = body[start..].find('>').map(|end| start + end + 1) else {
            break;
        };
        if !lower[start..open_end].contains("cre-spine") {
            scan = open_end;
            continue;
        }
        let Some(close) = lower[open_end..].find(closing).map(|end| open_end + end) else {
            break;
        };
        let end = close + closing.len();
        scan = end;
        let Some(picture) = picture_only_body(&body[open_end..close]) else {
            continue;
        };
        if picture.starts_with("cre-page-fit-") {
            continue;
        }
        // A `data:` picture is already in the markup; decode it so the painter
        // can read it back from the generated table like any other resource.
        let (key, bytes) = match data_uri_bytes(&picture) {
            Some(bytes) => {
                let key = format!("cre-data-image-{counter}");
                resources.insert(key.clone(), bytes.clone());
                (key, bytes)
            }
            None => {
                let key = normalize_path(&picture);
                let Some(bytes) = resources.get(&key) else {
                    continue;
                };
                (key, bytes)
            }
        };
        let Some((image_width, image_height)) = image_dimensions(&bytes) else {
            continue;
        };
        // Replace the part's content, but keep the anchors it carried: a KF8
        // part keeps its TOC anchor on the wrapping `<div>` (`id="k8-42-1337"`),
        // and that same element carries the book's own page-box CSS
        // (`div.fs { width:1072px; height:1448px; position:relative }`), which
        // sized the plate to the book's page instead of the reader's. Empty
        // `<a>` elements keep the navigation target without the box.
        let section = &body[open_end..close];
        let name = format!("cre-page-fit-{counter}");
        counter += 1;
        page_fit.insert(
            name.clone(),
            PageFitImage {
                source: key,
                width: image_width,
                height: image_height,
                contain: true,
            },
        );
        resources.insert(
            name.clone(),
            Arc::new(page_fit_svg(width, height).into_bytes()),
        );
        out.push_str(&body[cursor..open_end]);
        for anchor in section_anchor_ids(section) {
            out.push_str(&format!("<a id=\"{anchor}\"></a>"));
        }
        // A picture-only part can hold a small logo; only a picture that
        // covers the part should be scaled to the page.
        let class = if (image_width as f32 * image_height as f32) >= 0.5 * width * height {
            "cre-plate cre-page-picture"
        } else {
            "cre-plate"
        };
        out.push_str(&format!(
            "<img class=\"{class}\" src=\"{name}\" \
             style=\"display:block;max-width:100%;height:auto\" alt=\"\"/>"
        ));
        cursor = close;
    }
    out.push_str(&body[cursor..]);
    out
}

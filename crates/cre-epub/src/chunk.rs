//! Chunk assembly: pack spine documents into bounded HTML chunks.
//!
//! The builder owns the emit callback so decoding streams straight into the
//! caller's sink; no list of chunks is kept in memory.

use std::sync::Arc;

use anyhow::Result;

use cre_book::chunk::{find_closing_tag, split_body_html};
use cre_book::html::{
    encode_path, escape_attr, find_matching_close_tag, find_tag_end, next_tag_start,
    normalize_path, parse_attrs, replace_attribute_value, resolve_href, tag_name,
    value_without_fragment,
};
use cre_book::images::image_sources;

use crate::{
    DOM_BYTES_PER_HTML_BYTE, HtmlOptions, LazyResource, SpineDocument, SpineLayout, is_external,
    parent_dir,
};

/// One chunk-sized unit: a spine document, or one part of a document that is
/// larger than a chunk on its own.
pub(crate) struct Piece<'a> {
    pub(crate) doc: &'a SpineDocument,
    pub(crate) body: std::borrow::Cow<'a, str>,
    pub(crate) slot: u32,
    pub(crate) continuation: bool,
}

/// Greedily packs pieces into chunk HTML and hands each finished chunk to
/// `emit`. Holding the builder (not a `Vec<String>`) is what keeps the open
/// peak at one document plus one chunk.
// The head callback is supplied by the caller so this module does not know
// `EpubBook` (which in turn constructs the builder).
#[allow(clippy::type_complexity)]
pub(crate) struct ChunkBuilder<'a, F>
where
    F: FnMut(String) -> Result<()>,
{
    options: &'a HtmlOptions,
    html_head: Box<dyn FnMut(&HtmlOptions, &[&SpineDocument]) -> String + 'a>,
    max_bytes: usize,
    image_budget: Option<usize>,
    layout_bytes: usize,
    body: String,
    body_images: usize,
    chunk_docs: Vec<Arc<SpineDocument>>,
    emitted: usize,
    emit: F,
}

impl<'a, F> ChunkBuilder<'a, F>
where
    F: FnMut(String) -> Result<()>,
{
    pub(crate) fn new(
        options: &'a HtmlOptions,
        html_head: impl FnMut(&HtmlOptions, &[&SpineDocument]) -> String + 'a,
        max_bytes: usize,
        image_budget: Option<usize>,
        layout_bytes: usize,
        emit: F,
    ) -> Self {
        Self {
            options,
            html_head: Box::new(html_head),
            max_bytes,
            image_budget,
            layout_bytes,
            body: String::new(),
            body_images: 0,
            chunk_docs: Vec::new(),
            emitted: 0,
            emit,
        }
    }

    fn flush(&mut self) -> Result<()> {
        let docs: Vec<&SpineDocument> = self.chunk_docs.iter().map(|doc| doc.as_ref()).collect();
        let mut html = (self.html_head)(self.options, &docs);
        html.push_str(&self.body);
        html.push_str("</body></html>");
        (self.emit)(html)?;
        self.body.clear();
        self.chunk_docs.clear();
        self.emitted += 1;
        Ok(())
    }

    pub(crate) fn push(
        &mut self,
        doc: &Arc<SpineDocument>,
        piece: &Piece<'_>,
        images: usize,
    ) -> Result<()> {
        let fixed_layout = piece.doc.layout == SpineLayout::PrePaginated;
        if fixed_layout && !self.body.is_empty() {
            self.flush()?;
            self.body_images = 0;
        }
        let mut section = String::new();
        let body_html = svg_hrefs_to_book_paths(&piece.body, parent_dir(&piece.doc.href));
        push_section_html(
            &mut section,
            piece.doc,
            piece.slot,
            &body_html,
            piece.continuation,
        );
        if !self.chunk_docs.iter().any(|known| Arc::ptr_eq(known, doc)) {
            self.chunk_docs.push(Arc::clone(doc));
        }
        let over_text = !self.body.is_empty() && self.body.len() + section.len() > self.max_bytes;
        let over_images = self.image_budget.is_some_and(|budget| {
            !self.body.is_empty() && self.body_images > 0 && self.body_images + images > budget
        });
        // The text and image caps are separate, but a chunk holds both at the
        // same time: bound their sum against the layout budget too.
        let over_layout = self.layout_bytes != usize::MAX
            && !self.body.is_empty()
            && (self.body.len() + section.len()) * DOM_BYTES_PER_HTML_BYTE
                + self.body_images
                + images
                > self.layout_bytes;
        if over_text || over_images || over_layout {
            self.flush()?;
            self.body_images = 0;
        }
        self.body.push_str(&section);
        self.body_images += images;
        // A part that was split out is already at the size limit; keep it in
        // its own chunk so the layout budget holds.
        if fixed_layout || piece.continuation || piece.body.len() >= self.max_bytes {
            self.flush()?;
            self.body_images = 0;
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<()> {
        if !self.body.is_empty() || self.emitted == 0 {
            self.flush()?;
        }
        Ok(())
    }
}

pub(crate) fn push_section_html(
    out: &mut String,
    doc: &SpineDocument,
    slot: u32,
    body: &str,
    continuation: bool,
) {
    let nonlinear_attr = if doc.nonlinear {
        " data-spine-nonlinear=\"1\""
    } else {
        ""
    };
    // A continuation part stays inside the same spine document; it must not
    // add another page break (the chunk boundary already starts a page).
    let mut class = if continuation {
        "cre-spine-cont".to_string()
    } else {
        "cre-spine".to_string()
    };
    if let Some(extra) = doc
        .body_class
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        class.push(' ');
        class.push_str(extra);
    }
    // Mark the section as a page with the book's `<body>` styling (`<body
    // class="cover">` with a page-sized background): the engine makes it
    // page-tall, which is the canvas a body background covers in a browser.
    if doc.body_class.is_some() || doc.body_style.is_some() {
        class.push_str(" cre-page-body");
    }
    let style = doc
        .body_style
        .as_deref()
        .map(str::trim)
        .filter(|style| !style.is_empty())
        .map(|style| format!(" style=\"{}\"", escape_attr(style)))
        .unwrap_or_default();
    out.push_str(&format!(
        "<section class=\"{}\" data-spine-index=\"{slot}\" data-spine-real-index=\"{}\" \
         data-spine-id=\"{}\" data-spine-href=\"{}\"{nonlinear_attr}{style}>",
        escape_attr(&class),
        doc.index as u32 + 1,
        escape_attr(&doc.id),
        escape_attr(&normalize_path(&doc.href)),
    ));
    out.push_str(body);
    out.push_str("</section>");
}

/// True when the body carries no text of its own, only elements: an image
/// gallery, where splitting between images cannot break a paragraph.
pub(crate) fn body_is_image_only(body: &str) -> bool {
    let mut index = 0usize;
    while index < body.len() {
        let Some(open) = body[index..].find('<').map(|offset| index + offset) else {
            return body[index..].trim().is_empty();
        };
        if !body[index..open].trim().is_empty() {
            return false;
        }
        if body[open..].starts_with("<!--") {
            index = body[open..]
                .find("-->")
                .map(|offset| open + offset + 3)
                .unwrap_or(body.len());
            continue;
        }
        let Some(end) = find_tag_end(body, open) else {
            return false;
        };
        let name = tag_name(&body[open..end]);
        if matches!(name.as_str(), "script" | "style" | "textarea" | "title") {
            let close = find_closing_tag(body, end, &name).unwrap_or(body.len());
            if !body[end..close].trim().is_empty() {
                return false;
            }
            index = find_tag_end(body, close).unwrap_or(body.len());
            continue;
        }
        index = end;
    }
    true
}

/// Splits an image-only body so that each part's text DOM plus decoded images
/// fits `budget`.
///
/// The split points come from `split_body_html`, which cuts at element
/// boundaries and closes/re-opens the tags around the cut, so every part stays
/// valid HTML. Only bodies without text are split: cutting a paragraph would
/// move text onto another page, while an image gallery already puts each image
/// on its own page.
pub(crate) fn split_body_html_for_layout(
    body: &str,
    doc_dir: &str,
    provider: &LazyResource,
    budget: usize,
    depth: usize,
) -> Vec<String> {
    if budget == 0 || depth > 4 || body.len() < 2 || !body_is_image_only(body) {
        return vec![body.to_string()];
    }
    let images: usize = image_sources(body, doc_dir)
        .iter()
        .filter_map(|key| provider.estimated_decoded_bytes(key))
        .sum();
    let cost = body.len() * DOM_BYTES_PER_HTML_BYTE + images;
    if cost <= budget {
        return vec![body.to_string()];
    }
    let parts_wanted = cost.div_ceil(budget).max(1);
    let limit = (body.len() / parts_wanted).max(1);
    let parts = split_body_html(body, limit);
    if parts.len() <= 1 {
        return vec![body.to_string()];
    }
    let mut out = Vec::new();
    for part in parts {
        out.extend(split_body_html_for_layout(
            &part,
            doc_dir,
            provider,
            budget,
            depth + 1,
        ));
    }
    out
}

pub(crate) fn svg_hrefs_to_book_paths(html: &str, doc_dir: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while let Some(open_start) = next_tag_start(html, cursor, "<svg") {
        let Some((_close_start, close_end)) =
            find_matching_close_tag(html, open_start, "<svg", "</svg")
        else {
            break;
        };
        out.push_str(&html[cursor..open_start]);
        let block = &html[open_start..close_end];
        let mut block_out = String::with_capacity(block.len());
        let mut inner = 0usize;
        while let Some(start) = next_tag_start(block, inner, "<image") {
            let Some(end) = find_tag_end(block, start) else {
                break;
            };
            block_out.push_str(&block[inner..start]);
            let tag = &block[start..end];
            let attrs = parse_attrs(tag);
            let mut replaced = tag.to_string();
            if let Some(href) = attrs.get("xlink:href").or_else(|| attrs.get("href")) {
                let href = href.trim();
                if !href.is_empty() && !href.starts_with("data:") && !is_external(href) {
                    let resolved = resolve_href(doc_dir, &value_without_fragment(href));
                    let url = format!("cre://book/{}", encode_path(&resolved));
                    replaced = replace_attribute_value(tag, "xlink:href", &url)
                        .or_else(|| replace_attribute_value(tag, "href", &url))
                        .unwrap_or(replaced);
                }
            }
            block_out.push_str(&replaced);
            inner = end;
        }
        block_out.push_str(&block[inner..]);
        out.push_str(&block_out);
        cursor = close_end;
    }
    if cursor == 0 {
        return html.to_string();
    }
    out.push_str(&html[cursor..]);
    out
}

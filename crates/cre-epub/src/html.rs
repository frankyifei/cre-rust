//! Spine document rewriting: body extraction, URL/CSS rewriting and the
//! image-fit markup used by the chunk generator.
//!
//! These functions operate on one decoded XHTML document at a time. They are
//! grouped here so the crate root can stay focused on the container, the lazy
//! resource provider and the chunk builder.

use std::collections::HashMap;
use std::sync::Arc;

use percent_encoding::percent_decode_str;

use cre_book::html::{
    encode_path, escape_attr, file_extension, find_matching_close_tag, find_tag_end, is_external,
    next_tag_start, normalize_path, parse_attrs, resolve_href, tag_name, value_without_fragment,
};
use cre_book::images::PageFitImage;

use crate::{LazyResource, SpineLayout, parent_dir};

/// Memory a chunk's text costs per byte of generated HTML (DOM nodes,
/// computed styles and line boxes). Matches `cre-lib`'s chunk planner.
pub(crate) fn extract_body(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let body_start = lower.find("<body")?;
    let open_end = lower[body_start..].find('>')? + body_start + 1;
    let close_start = lower.rfind("</body")?;
    if close_start <= open_end {
        return None;
    }
    Some(html[open_end..close_start].to_string())
}

pub(crate) fn body_attributes(html: &str) -> HashMap<String, String> {
    let lower = html.to_ascii_lowercase();
    let Some(body_start) = lower.find("<body") else {
        return HashMap::new();
    };
    let Some(rel_end) = lower[body_start..].find('>') else {
        return HashMap::new();
    };
    let end = body_start + rel_end;
    parse_attrs(&html[body_start..=end])
}

pub(crate) fn extract_styles(
    html: &str,
    opf_dir: &str,
    doc_path: &str,
) -> (Vec<String>, Vec<String>) {
    let lower = html.to_ascii_lowercase();
    let head_end = lower.find("</head").unwrap_or(html.len());
    let head = &html[..head_end];
    let doc_dir = parent_dir(doc_path);
    let mut css_urls = Vec::new();
    let mut styles = Vec::new();

    let mut cursor = 0;
    while let Some(pos) = head[cursor..].find("<link") {
        let start = cursor + pos;
        let end = head[start..]
            .find('>')
            .map(|p| p + start + 1)
            .unwrap_or(head.len());
        let tag = &head[start..end];
        let attrs = parse_attrs(tag);
        let rel = attrs
            .get("rel")
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if rel.split_ascii_whitespace().any(|r| r == "stylesheet")
            && let Some(href) = attrs.get("href")
        {
            let path = resolve_href(doc_dir, href);
            css_urls.push(format!(
                "cre://book/{}",
                encode_path(&normalize_path(&path))
            ));
        }
        cursor = end;
    }

    let mut cursor = 0;
    while let Some(pos) = lower[cursor..].find("<style") {
        let start = cursor + pos;
        let text_start = lower[start..]
            .find('>')
            .map(|p| p + start + 1)
            .unwrap_or(start);
        let Some(close) = lower[text_start..].find("</style") else {
            break;
        };
        let text_end = text_start + close;
        let css = clean_css(&html[text_start..text_end]);
        if !css.is_empty() {
            styles.push(rewrite_css_urls(&css, doc_dir));
        }
        cursor = text_end + 8;
    }

    let _ = opf_dir;
    (css_urls, styles)
}

/// Rewrites `url(...)` references inside a stylesheet so they point at the book
/// (`cre://book/...`). Background images declared in a document's CSS are
/// relative to that document otherwise, and the chunk's HTML lives at the book
/// root, so they silently failed to load.
pub(crate) fn rewrite_css_urls(css: &str, doc_dir: &str) -> String {
    let lower = css.to_ascii_lowercase();
    if !lower.contains("url(") {
        return css.to_string();
    }
    let mut out = String::with_capacity(css.len() + 64);
    let mut i = 0usize;
    while let Some(rel) = lower[i..].find("url(") {
        let start = i + rel;
        out.push_str(&css[i..start]);
        let mut j = start + 4;
        while j < css.len() && css.as_bytes()[j].is_ascii_whitespace() {
            j += 1;
        }
        let quote = css
            .as_bytes()
            .get(j)
            .copied()
            .filter(|byte| *byte == b'"' || *byte == b'\'');
        if quote.is_some() {
            j += 1;
        }
        let arg_start = j;
        while j < css.len() {
            let byte = css.as_bytes()[j];
            if quote.is_some_and(|q| byte == q) || (quote.is_none() && byte == b')') {
                break;
            }
            j += 1;
        }
        let arg = css[arg_start..j].trim();
        let mut end = j;
        if quote.is_some() && css.as_bytes().get(end) == quote.as_ref() {
            end += 1;
        }
        while end < css.len() && css.as_bytes()[end].is_ascii_whitespace() {
            end += 1;
        }
        if css.as_bytes().get(end) == Some(&b')') {
            end += 1;
        }
        if arg.is_empty() || is_external(arg) {
            out.push_str(&css[start..end]);
        } else {
            let path = resolve_href(doc_dir, &value_without_fragment(arg));
            out.push_str(&format!(
                "url(\"cre://book/{}\")",
                encode_path(&normalize_path(&path))
            ));
        }
        i = end;
        if i >= css.len() {
            break;
        }
    }
    out.push_str(&css[i..]);
    out
}

pub(crate) fn clean_css(raw: &str) -> String {
    let mut css = raw.trim();
    loop {
        let mut changed = false;
        if let Some(rest) = css.strip_prefix("<![CDATA[") {
            css = rest.trim();
            changed = true;
        }
        if let Some(rest) = css.strip_prefix("<!--") {
            css = rest.trim();
            changed = true;
        }
        if let Some(rest) = css.strip_suffix("]]>") {
            css = rest.trim_end();
            changed = true;
        }
        if let Some(rest) = css.strip_suffix("-->") {
            css = rest.trim_end();
            changed = true;
        }
        if !changed {
            break;
        }
    }
    css.to_string()
}

pub(crate) fn rewrite_urls(body: &str, doc_dir: &str, opf_dir: &str) -> String {
    let mut out = String::with_capacity(body.len() + 128);
    let mut i = 0;
    while i < body.len() {
        let Some(rel) = body[i..].find('<') else {
            out.push_str(&body[i..]);
            break;
        };
        let tag_start = i + rel;
        out.push_str(&body[i..tag_start]);
        let Some(rel_end) = body[tag_start..].find('>') else {
            out.push_str(&body[tag_start..]);
            break;
        };
        let tag_end = tag_start + rel_end + 1;
        let tag = &body[tag_start..tag_end];
        out.push_str(&rewrite_tag(tag, doc_dir, opf_dir));
        i = tag_end;
    }
    out
}

pub(crate) fn rewrite_tag(tag: &str, doc_dir: &str, opf_dir: &str) -> String {
    if tag.starts_with("<!") || tag.starts_with("<?") || tag.starts_with("</") {
        return tag.to_string();
    }
    let mut out = String::with_capacity(tag.len() + 64);
    let mut i = 0;
    while i < tag.len() {
        let Some(c) = tag[i..].chars().next() else {
            break;
        };
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            i += c.len_utf8();
            while i < tag.len() {
                let ch = tag[i..].chars().next().unwrap();
                if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | ':') {
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
            let name = &tag[start..i];
            let lower = name.to_ascii_lowercase();
            out.push_str(name);
            if matches!(lower.as_str(), "src" | "href" | "poster" | "data" | "style") {
                while i < tag.len() && tag[i..].chars().next().is_some_and(|c| c.is_whitespace()) {
                    out.push(tag[i..].chars().next().unwrap());
                    i += 1;
                }
                if i < tag.len() && tag[i..].starts_with('=') {
                    out.push('=');
                    i += 1;
                    while i < tag.len()
                        && tag[i..].chars().next().is_some_and(|c| c.is_whitespace())
                    {
                        out.push(tag[i..].chars().next().unwrap());
                        i += 1;
                    }
                    if i < tag.len() {
                        let quote = tag[i..].chars().next().unwrap();
                        if quote == '"' || quote == '\'' {
                            i += 1;
                            let value_start = i;
                            while i < tag.len() {
                                let ch = tag[i..].chars().next().unwrap();
                                if ch == quote {
                                    break;
                                }
                                i += ch.len_utf8();
                            }
                            let value = &tag[value_start..i];
                            let rewritten = if lower == "style" {
                                // CSS in a `style` attribute carries its own
                                // `url(...)` references (background images).
                                rewrite_css_urls(value, doc_dir)
                            } else if is_external(value) {
                                value.to_string()
                            } else {
                                let path = resolve_href(doc_dir, &value_without_fragment(value));
                                let mut url =
                                    format!("cre://book/{}", encode_path(&normalize_path(&path)));
                                if let Some(fragment) = value.split_once('#').map(|(_, f)| f) {
                                    url.push('#');
                                    url.push_str(fragment);
                                }
                                url
                            };
                            out.push(quote);
                            out.push_str(&escape_attr(&rewritten));
                            out.push(quote);
                            if i < tag.len() {
                                i += 1;
                            }
                        } else {
                            let value_start = i;
                            while i < tag.len() {
                                let ch = tag[i..].chars().next().unwrap();
                                if ch.is_whitespace() || ch == '>' {
                                    break;
                                }
                                i += ch.len_utf8();
                            }
                            let value = &tag[value_start..i];
                            let rewritten = if lower == "style" {
                                // CSS in a `style` attribute carries its own
                                // `url(...)` references (background images).
                                rewrite_css_urls(value, doc_dir)
                            } else if is_external(value) {
                                value.to_string()
                            } else {
                                let path = resolve_href(doc_dir, &value_without_fragment(value));
                                let mut url =
                                    format!("cre://book/{}", encode_path(&normalize_path(&path)));
                                if let Some(fragment) = value.split_once('#').map(|(_, f)| f) {
                                    url.push('#');
                                    url.push_str(fragment);
                                }
                                url
                            };
                            out.push_str(&escape_attr(&rewritten));
                        }
                    }
                }
            }
        } else {
            out.push(c);
            i += c.len_utf8();
        }
    }
    let _ = opf_dir;
    out
}

pub(crate) fn is_html_resource(media_type: &str, href: &str) -> bool {
    if media_type.to_ascii_lowercase().contains("html") {
        return true;
    }
    matches!(file_extension(href).as_str(), "xhtml" | "html" | "htm")
}

/// True for resources that a reading system can show as an image page when
/// they appear directly in the spine.
pub(crate) fn is_image_resource(media_type: &str, href: &str) -> bool {
    if media_type.to_ascii_lowercase().starts_with("image/") {
        return true;
    }
    matches!(
        file_extension(href).as_str(),
        "svg" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    )
}

pub(crate) fn is_svg_resource(media_type: &str, href: &str) -> bool {
    media_type.eq_ignore_ascii_case("image/svg+xml") || file_extension(href) == "svg"
}

pub(crate) fn spine_layout(properties: &str, global: SpineLayout) -> SpineLayout {
    // When a spine item repeats the layout property, the first occurrence wins
    // (`fxl-spine-overrides_duplicate` overrides to reflowable and then writes
    // pre-paginated again; the document must stay reflowable).
    for property in properties.split_whitespace() {
        match property.to_ascii_lowercase().as_str() {
            "rendition:layout-pre-paginated" | "rendition:layout-pre-paginated-spreads" => {
                return SpineLayout::PrePaginated;
            }
            "rendition:layout-reflowable" => return SpineLayout::Reflowable,
            _ => {}
        }
    }
    global
}

pub(crate) fn rewrite_inline_svg_image_blocks(
    html: &str,
    doc_dir: &str,
    provider: &LazyResource,
) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;

    while cursor < html.len() {
        let Some(open_start) = next_tag_start(&lower, cursor, "<svg") else {
            out.push_str(&html[cursor..]);
            break;
        };
        out.push_str(&html[cursor..open_start]);

        let Some((close_start, close_end)) =
            find_matching_close_tag(&lower, open_start, "<svg", "</svg")
        else {
            out.push_str(&html[open_start..]);
            break;
        };

        if let Some(replacement) =
            replace_image_only_svg_block(html, open_start, close_start, doc_dir, provider)
        {
            out.push_str(&replacement);
        } else {
            out.push_str(&html[open_start..close_end]);
        }
        cursor = close_end;
    }

    out
}

pub(crate) fn replace_image_only_svg_block(
    html: &str,
    open_start: usize,
    close_start: usize,
    doc_dir: &str,
    provider: &LazyResource,
) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let svg_open_end = find_tag_end(html, open_start)?;
    if svg_open_end >= close_start {
        return None;
    }

    let image_start = next_tag_start(&lower, svg_open_end, "<image")?;
    if next_tag_start(&lower, image_start + "<image".len(), "<image").is_some() {
        return None;
    }
    let image_end = find_tag_end(html, image_start)?;
    if image_end >= close_start {
        return None;
    }
    let overlays_are_invisible = |from: usize, to: usize| -> bool {
        if !has_element_tag(html, from, to) {
            return !has_meaningful_text(&html[from..to]);
        }
        svg_overlays_are_invisible(html, from, to)
    };
    if !overlays_are_invisible(svg_open_end, image_start)
        || !overlays_are_invisible(image_end, close_start)
    {
        return None;
    }

    let svg_tag = &html[open_start..svg_open_end];
    let image_tag = &html[image_start..image_end];
    let svg_attrs = parse_attrs(svg_tag);
    let image_attrs = parse_attrs(image_tag);

    let href = image_attrs
        .get("xlink:href")
        .or_else(|| image_attrs.get("href"))?;
    let href = href.trim();
    if href.is_empty() || is_external(href) {
        return None;
    }

    let image_key = resolve_href(doc_dir, &value_without_fragment(href));
    // The block is an image with a viewBox, not a drawing: point an <img>
    // straight at it instead of duplicating its bytes base64 inside a
    // generated SVG wrapper. That keeps the resource cache free for the real
    // resources and lets the image be decoded like any other <img>.
    provider.get(&image_key)?;

    Some(svg_image_tag(&image_key, &svg_attrs, &image_attrs))
}

/// True when the markup in `from..to` only holds invisible image-map
/// hotspots: `<a>` wrappers and `<rect>`s with no fill.
///
/// The SVG painter this replaces draws such a page's shapes but not its
/// `<image>`, so an image map renders blank; the caller turns the block into an
/// `<img>` instead (the hotspots are invisible, so only their links are lost).
pub(crate) fn svg_overlays_are_invisible(html: &str, from: usize, to: usize) -> bool {
    let mut index = from;
    while index < to {
        let Some(open) = html[index..to].find('<').map(|offset| index + offset) else {
            return html[index..to].trim().is_empty();
        };
        if html[open..].starts_with("<!--") {
            index = html[open..to]
                .find("-->")
                .map(|offset| open + offset + 3)
                .unwrap_or(to);
            continue;
        }
        let Some(end) = find_tag_end(html, open) else {
            return false;
        };
        let raw = &html[open..end];
        let name = tag_name(raw);
        match name.as_str() {
            "a" | "g" | "title" | "desc" | "defs" | "metadata" => {}
            "rect" | "circle" | "ellipse" | "polygon" | "polyline" | "path" => {
                let attrs = parse_attrs(raw);
                let invisible = attrs
                    .get("fill-opacity")
                    .is_some_and(|value| value.trim() == "0" || value.trim() == "0.0")
                    || attrs
                        .get("opacity")
                        .is_some_and(|value| value.trim() == "0" || value.trim() == "0.0")
                    || attrs
                        .get("fill")
                        .is_some_and(|value| value.trim().eq_ignore_ascii_case("none"));
                if !invisible {
                    return false;
                }
            }
            _ => return false,
        }
        index = end;
    }
    true
}

pub(crate) fn svg_image_tag(
    image_key: &str,
    svg_attrs: &HashMap<String, String>,
    image_attrs: &HashMap<String, String>,
) -> String {
    let src = format!("cre://book/{}", encode_path(image_key));
    let mut tag = format!("<img src=\"{}\"", escape_attr(&src));
    if let Some(id) = svg_attrs.get("id").or_else(|| image_attrs.get("id")) {
        tag.push_str(&format!(" id=\"{}\"", escape_attr(id)));
    }
    if let Some(class) = svg_attrs.get("class").or_else(|| image_attrs.get("class")) {
        tag.push_str(&format!(" class=\"{}\"", escape_attr(class)));
    }
    if let Some(alt) = image_attrs.get("alt").or_else(|| svg_attrs.get("alt")) {
        tag.push_str(&format!(" alt=\"{}\"", escape_attr(alt)));
    }
    tag.push_str(" style=\"max-width:100%;height:auto\">");
    tag
}

pub(crate) fn has_element_tag(text: &str, start: usize, end: usize) -> bool {
    let Some(segment) = text.get(start..end) else {
        return true;
    };
    let mut i = 0;
    while let Some(rel) = segment[i..].find('<') {
        let tag_pos = i + rel + 1;
        if tag_pos < segment.len() {
            let first = segment[tag_pos..].chars().next().unwrap();
            if first.is_ascii_alphabetic() {
                return true;
            }
            if first == '/' {
                let after = segment[tag_pos + 1..].chars().next();
                if after.is_some_and(|c| c.is_ascii_alphabetic()) {
                    return true;
                }
            }
        }
        i += rel + 1;
    }
    false
}

pub(crate) fn has_meaningful_text(text: &str) -> bool {
    let mut i = 0;
    while i < text.len() {
        match text[i..].find('<') {
            Some(rel) if text[i + rel..].starts_with("<!--") => {
                let comment_start = i + rel;
                if let Some(comment_end) = text[comment_start..].find("-->") {
                    i = comment_start + comment_end + 3;
                } else {
                    i = text.len();
                }
            }
            Some(_) => return true,
            None => return text[i..].chars().any(|c| !c.is_whitespace()),
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn rewrite_full_page_image_tags(
    html: &str,
    doc_dir: &str,
    provider: &LazyResource,
    generated: &mut HashMap<String, Arc<Vec<u8>>>,
    page_fit: &mut HashMap<String, PageFitImage>,
    generated_counter: &mut usize,
    available: (f32, f32),
    image_only: bool,
) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;

    while let Some(open_start) = next_tag_start(&lower, cursor, "<img") {
        let Some(close_end) = find_tag_end(html, open_start) else {
            out.push_str(&html[cursor..]);
            return out;
        };
        out.push_str(&html[cursor..open_start]);

        if let Some(replacement) = full_page_image_replacement(
            &html[open_start..close_end],
            doc_dir,
            provider,
            generated,
            page_fit,
            generated_counter,
            available,
            image_only,
        ) {
            out.push_str(&replacement);
        } else {
            out.push_str(&html[open_start..close_end]);
        }
        cursor = close_end;
    }

    out.push_str(&html[cursor..]);
    out
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn full_page_image_replacement(
    tag: &str,
    doc_dir: &str,
    provider: &LazyResource,
    generated: &mut HashMap<String, Arc<Vec<u8>>>,
    page_fit: &mut HashMap<String, PageFitImage>,
    generated_counter: &mut usize,
    available: (f32, f32),
    image_only: bool,
) -> Option<String> {
    let (available_width, available_height) = available;
    let attrs = parse_attrs(tag);
    let full_height = image_only
        || attrs
            .get("style")
            .is_some_and(|style| style_has_full_height(style));
    let src = attrs.get("src").map(String::as_str).unwrap_or_default();
    let src = src.trim();
    if src.is_empty() || src.starts_with("data:") {
        return None;
    }

    // The inline-SVG rewrite turns an SVG-backed image into
    // `cre://book/<key>`. Treat our own scheme like a relative source;
    // rejecting every `://` here skipped the fit style for exactly those
    // full-page images, so a tall image got its own page after a blank one.
    let image_key = if let Some(relative) = src.strip_prefix("cre://book/") {
        let relative = percent_decode_str(relative).decode_utf8_lossy();
        normalize_path(&relative)
    } else {
        if src.contains("://") {
            return None;
        }
        resolve_href(doc_dir, src)
    };
    // Only the header decides the fit: reading the whole picture here made
    // opening an illustrated book decompress every image once.
    let probe = cre_book::images::probe_image(provider, &image_key)?;
    let is_svg = probe.mime == "image/svg+xml" || image_key.ends_with(".svg");
    if !full_height {
        // A raster image only needs a fit style when its natural width would
        // overflow the content height. SVG dimensions are harder to read
        // reliably here, so cap every SVG image; max-width/max-height never
        // enlarge a small icon.
        if let Some((width, height)) = probe.size {
            let scaled_height = available_width * height as f32 / width.max(1) as f32;
            if scaled_height <= available_height + 0.5 && !is_svg {
                return None;
            }
        } else if !is_svg {
            return None;
        }
        return Some(image_fit_tag(&attrs, &image_key, available_height));
    }

    if probe.mime == "image/svg+xml" {
        return None;
    }
    // The wrapper's size is the page's; the picture is contained in it when
    // its own size is known (the normal case) and fills it otherwise.
    let dimensions = probe.size;
    let (width, height) = dimensions.unwrap_or((
        available_width.round().max(1.0) as u32,
        available_height.round().max(1.0) as u32,
    ));
    *generated_counter += 1;
    let generated_key = generated_full_page_image_key(*generated_counter);
    let svg = full_page_image_svg_document(available_width, available_height);
    generated.insert(generated_key.clone(), Arc::new(svg.into_bytes()));
    page_fit.insert(
        generated_key.clone(),
        PageFitImage {
            source: image_key.clone(),
            width,
            height,
            contain: dimensions.is_some(),
        },
    );

    // A picture-only page can hold a small logo just as well as a cover; only
    // a picture that covers the page should be scaled to it.
    let page_picture = dimensions.is_some_and(|(width, height)| {
        width as f32 * height as f32 >= 0.5 * available_width * available_height
    });
    Some(full_page_image_tag(&generated_key, &attrs, page_picture))
}

/// True when the document's body holds exactly one image and no text: the
/// "cover page" case, which the reader scales to the screen.
pub(crate) fn document_is_single_image(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    if lower.matches("<img").count() != 1 {
        return false;
    }
    let body_start = lower
        .find("<body")
        .and_then(|at| lower[at..].find('>').map(|o| at + o + 1));
    let body_end = lower.rfind("</body").unwrap_or(lower.len());
    let body = match body_start {
        Some(start) if start <= body_end => &html[start..body_end],
        _ => html,
    };
    let mut text = String::with_capacity(body.len() / 4);
    let mut in_tag = false;
    for ch in body.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(ch),
            _ => {}
        }
    }
    text.trim().is_empty()
}

pub(crate) fn generated_full_page_image_key(counter: usize) -> String {
    format!("cre-page-fit-{counter}.svg")
}

/// A transparent SVG of the page's size standing in for an inlined picture.
///
/// The renderer paints the original image into this box with `contain`, the
/// same fit the old `preserveAspectRatio="xMidYMid meet"` wrapper used, so the
/// page looks identical without a base64 copy of the image in memory.
pub(crate) fn full_page_image_svg_document(width: f32, height: f32) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width:.0}\" height=\"{height:.0}\" viewBox=\"0 0 {width:.0} {height:.0}\"></svg>"
    )
}

/// A lone image that is taller than the page. Blitz scales an image with
/// `max-width`/`max-height` and automatic width/height, so a style is enough;
/// no generated SVG or base64 copy is needed.
pub(crate) fn image_fit_tag(
    image_attrs: &HashMap<String, String>,
    image_key: &str,
    available_height: f32,
) -> String {
    let src = format!("cre://book/{}", encode_path(image_key));
    let mut tag = format!("<img src=\"{}\"", escape_attr(&src));
    if let Some(id) = image_attrs.get("id") {
        tag.push_str(&format!(" id=\"{}\"", escape_attr(id)));
    }
    if let Some(class) = image_attrs.get("class") {
        tag.push_str(&format!(" class=\"{}\"", escape_attr(class)));
    }
    if let Some(alt) = image_attrs.get("alt") {
        tag.push_str(&format!(" alt=\"{}\"", escape_attr(alt)));
    }
    let mut style = image_attrs.get("style").cloned().unwrap_or_default();
    if !style.trim().is_empty() && !style.trim_end().ends_with(';') {
        style.push(';');
    }
    style.push_str(&format!(
        "max-width:100%;max-height:{:.0}px;width:auto;height:auto",
        available_height
    ));
    tag.push_str(&format!(" style=\"{}\">", escape_attr(&style)));
    tag
}

pub(crate) fn full_page_image_tag(
    generated_key: &str,
    image_attrs: &HashMap<String, String>,
    page_picture: bool,
) -> String {
    let src = format!("cre://book/{}", encode_path(generated_key));
    let mut tag = format!("<img src=\"{}\"", escape_attr(&src));
    if let Some(id) = image_attrs.get("id") {
        tag.push_str(&format!(" id=\"{}\"", escape_attr(id)));
    }
    let mut class = image_attrs.get("class").cloned().unwrap_or_default();
    if page_picture {
        if !class.is_empty() {
            class.push(' ');
        }
        class.push_str("cre-page-picture");
    }
    if !class.is_empty() {
        tag.push_str(&format!(" class=\"{}\"", escape_attr(&class)));
    }
    if let Some(alt) = image_attrs.get("alt") {
        tag.push_str(&format!(" alt=\"{}\"", escape_attr(alt)));
    }
    tag.push_str(" style=\"max-width:100%;height:auto\">");
    tag
}

pub(crate) fn style_has_full_height(style: &str) -> bool {
    for declaration in style.split(';') {
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        if !property.trim().eq_ignore_ascii_case("height") {
            continue;
        }
        let value = value.trim().trim_end_matches('!').trim();
        if value.eq_ignore_ascii_case("100%") {
            return true;
        }
    }
    false
}

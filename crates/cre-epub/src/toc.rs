//! OPF metadata and navigation document parsing.
//!
//! These helpers turn the archive XML into the plain data structs the book
//! builder consumes; no resource I/O happens here. NCX, EPUB3 navigation and
//! page maps share the XML and path helpers at the bottom of this module.
//!
//! `decode_text`, `resolve_href`, `parent_dir`, `parse_attrs` and the
//! html helpers come from `cre_book` directly or through the crate-root
//! re-exports.

use anyhow::{Context, Result};

use cre_book::html::parse_attrs;

use crate::{FixedViewport, LazyResource, ManifestItem, PageMapItem, TocItem, normalize_path};

pub(crate) const DOM_BYTES_PER_HTML_BYTE: usize = 128;

pub(crate) fn parse_container(bytes: &[u8]) -> Result<String> {
    let text = decode_text(bytes);
    let doc = roxmltree::Document::parse(&text).context("parse META-INF/container.xml")?;
    let rootfile = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "rootfile")
        .context("container.xml has no rootfile")?;
    let path = rootfile
        .attribute("full-path")
        .context("container.xml rootfile has no full-path")?;
    Ok(normalize_path(path))
}

pub(crate) fn first_child_text(root: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    root.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == name)
        .and_then(|n| n.text())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn element_texts(root: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    let mut values = Vec::new();
    for node in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == name)
    {
        let Some(text) = node
            .text()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if !values.contains(&text) {
            values.push(text);
        }
    }
    (!values.is_empty()).then(|| values.join(", "))
}

pub(crate) fn meta_content(root: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    root.descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "meta")
        .find(|n| {
            n.attribute("name")
                .is_some_and(|value| value.eq_ignore_ascii_case(name))
        })
        .and_then(|n| n.attribute("content"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn meta_property_text(root: roxmltree::Node<'_, '_>, property: &str) -> Option<String> {
    root.descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "meta")
        .find(|n| {
            n.attribute("property")
                .is_some_and(|value| value.eq_ignore_ascii_case(property))
        })
        .and_then(|n| n.text())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn parse_viewport(html: &str) -> Option<FixedViewport> {
    let lower = html.to_ascii_lowercase();
    let mut search = 0usize;
    while let Some(rel) = lower[search..].find('<') {
        let start = search + rel;
        let Some(rel_end) = lower[start..].find('>') else {
            break;
        };
        let end = start + rel_end;
        let tag = &html[start..=end];
        search = end + 1;
        if !tag.to_ascii_lowercase().starts_with("<meta") {
            continue;
        }
        let attrs = parse_attrs(tag);
        if !attrs
            .get("name")
            .is_some_and(|value| value.eq_ignore_ascii_case("viewport"))
        {
            continue;
        }
        // Only the first viewport declaration in the document is used, even if
        // it is invalid; later declarations must be ignored.
        let content = attrs.get("content")?;
        return parse_viewport_content(content);
    }
    None
}

pub(crate) fn parse_viewport_content(content: &str) -> Option<FixedViewport> {
    let mut width = None;
    let mut height = None;
    let mut has_device_width = false;
    let mut has_device_height = false;
    for part in content.split([',', ';', ' ']) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        // The first occurrence of width/height wins; later duplicates are
        // ignored (EPUB FXL allows repeating a declaration, and the first one
        // is the effective value).
        match key.as_str() {
            "width" if width.is_none() && !has_device_width => {
                if value.eq_ignore_ascii_case("device-width") {
                    has_device_width = true;
                } else {
                    width = parse_css_number(value);
                }
            }
            "height" if height.is_none() && !has_device_height => {
                if value.eq_ignore_ascii_case("device-height") {
                    has_device_height = true;
                } else {
                    height = parse_css_number(value);
                }
            }
            _ => {}
        }
    }
    if has_device_width || has_device_height {
        return Some(FixedViewport::Device);
    }
    if let (Some(width), Some(height)) = (width, height)
        && width > 0.0
        && height > 0.0
    {
        return Some(FixedViewport::Size(width, height));
    }
    None
}

/// Parses the leading numeric part of a CSS length, ignoring units. EPUB FXL
/// viewport declarations are unitless pixels, but some books write `1000px` or
/// even `600mm`; the numeric value is still the intended viewport dimension
/// (`lay-fxl-xhtml-icb_units` expects both pages to look identical).
pub(crate) fn parse_css_number(value: &str) -> Option<f32> {
    let value = value.trim();
    let end = value
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
        .unwrap_or(value.len());
    let number = value[..end].parse::<f32>().ok()?;
    (number.is_finite() && number > 0.0).then_some(number)
}

/// The initial containing block of a standalone SVG spine document is its
/// `viewBox`, falling back to explicit width/height.
pub(crate) fn parse_svg_viewport(svg: &str) -> Option<FixedViewport> {
    let lower = svg.to_ascii_lowercase();
    let start = lower.find("<svg")?;
    let end = start + lower[start..].find('>')?;
    let attrs = parse_attrs(&svg[start..=end]);
    if let Some(view_box) = attrs.get("viewbox") {
        let parts: Vec<f32> = view_box
            .split([' ', ','])
            .filter(|part| !part.trim().is_empty())
            .filter_map(|part| part.trim().parse::<f32>().ok())
            .collect();
        if parts.len() == 4 {
            let width = parts[2].abs();
            let height = parts[3].abs();
            if width > 0.0 && height > 0.0 {
                return Some(FixedViewport::Size(width, height));
            }
        }
    }
    let width = attrs.get("width").and_then(|value| parse_css_number(value));
    let height = attrs
        .get("height")
        .and_then(|value| parse_css_number(value));
    match (width, height) {
        (Some(width), Some(height)) => Some(FixedViewport::Size(width, height)),
        _ => None,
    }
}

pub(crate) fn parse_toc(
    ncx_bytes_hint: &[u8],
    spine_node: roxmltree::Node<'_, '_>,
    manifest: &[ManifestItem],
    opf_dir: &str,
    provider: &LazyResource,
) -> Vec<TocItem> {
    let _ = ncx_bytes_hint;
    let _ = opf_dir;
    let mut out = Vec::new();

    if let Some(toc_id) = spine_node.attribute("toc")
        && let Some(item) = manifest.iter().find(|item| item.id == toc_id)
        && let Some(bytes) = provider.get(&item.href)
    {
        parse_ncx(&bytes, parent_dir(&item.href), &mut out);
    }

    if out.is_empty() {
        let nav_item = manifest
            .iter()
            .find(|item| item.properties.split_whitespace().any(|prop| prop == "nav"));
        if let Some(item) = nav_item
            && let Some(bytes) = provider.get(&item.href)
        {
            parse_epub3_nav(&bytes, parent_dir(&item.href), &mut out);
        }
    }

    out
}

pub(crate) fn parse_ncx(bytes: &[u8], base_dir: &str, out: &mut Vec<TocItem>) {
    let text = decode_text(bytes);
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = match roxmltree::Document::parse_with_options(&text, options) {
        Ok(doc) => doc,
        Err(_) => return,
    };
    let root = doc.root_element();
    if root.tag_name().name() != "ncx" {
        return;
    }
    let Some(nav_map) = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "navMap")
    else {
        return;
    };
    for nav_point in nav_map
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "navPoint")
    {
        parse_ncx_point(nav_point, 1, base_dir, out);
    }
}

fn parse_ncx_point(
    node: roxmltree::Node<'_, '_>,
    depth: usize,
    base_dir: &str,
    out: &mut Vec<TocItem>,
) {
    let title = child_text(node, "navLabel").unwrap_or_default();
    let href = node
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "content")
        .and_then(|n| n.attribute("src"))
        .unwrap_or_default();
    let href = resolve_toc_href(base_dir, href);
    if !href.is_empty() {
        out.push(TocItem { title, href, depth });
    }
    for child in node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "navPoint")
    {
        parse_ncx_point(child, depth + 1, base_dir, out);
    }
}

fn parse_epub3_nav(bytes: &[u8], base_dir: &str, out: &mut Vec<TocItem>) {
    let text = decode_text(bytes);
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let Ok(doc) = roxmltree::Document::parse_with_options(&text, options) else {
        return;
    };
    let root = doc.root_element();
    let Some(nav) = root
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "nav" && has_epub_type(*n, "toc"))
    else {
        return;
    };
    let Some(ol) = nav
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "ol")
    else {
        return;
    };
    parse_nav_ol(ol, 1, base_dir, out);
}

fn parse_nav_ol(ol: roxmltree::Node<'_, '_>, depth: usize, base_dir: &str, out: &mut Vec<TocItem>) {
    for li in ol
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "li")
    {
        if let Some(anchor) = li
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "a")
        {
            let title = descendant_text(anchor).unwrap_or_default();
            let href = resolve_toc_href(base_dir, anchor.attribute("href").unwrap_or_default());
            if !href.is_empty() {
                out.push(TocItem { title, href, depth });
            }
        }
        for child in li
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "ol")
        {
            parse_nav_ol(child, depth + 1, base_dir, out);
        }
    }
}

pub(crate) fn parse_page_map(
    spine_node: roxmltree::Node<'_, '_>,
    manifest: &[ManifestItem],
    opf_dir: &str,
    provider: &LazyResource,
) -> (String, Vec<PageMapItem>) {
    let _ = opf_dir;
    if let Some(item) = manifest.iter().find(|item| {
        item.properties
            .split_whitespace()
            .any(|property| property == "page-list")
    }) && let Some(bytes) = provider.get(&item.href)
    {
        let mut out = Vec::new();
        parse_epub3_page_list(&bytes, parent_dir(&item.href), &mut out);
        if !out.is_empty() {
            return ("page-list".to_string(), out);
        }
    }

    if let Some(toc_id) = spine_node.attribute("toc")
        && let Some(item) = manifest.iter().find(|item| item.id == toc_id)
        && let Some(bytes) = provider.get(&item.href)
    {
        let mut out = Vec::new();
        parse_ncx_page_map(&bytes, parent_dir(&item.href), &mut out);
        if !out.is_empty() {
            return ("ncx".to_string(), out);
        }
    }

    for item in manifest
        .iter()
        .filter(|item| item.media_type == "application/x-dtbncx+xml")
    {
        if let Some(bytes) = provider.get(&item.href) {
            let mut out = Vec::new();
            parse_ncx_page_map(&bytes, parent_dir(&item.href), &mut out);
            if !out.is_empty() {
                return ("ncx".to_string(), out);
            }
        }
    }

    ("page-list".to_string(), Vec::new())
}

fn parse_epub3_page_list(bytes: &[u8], base_dir: &str, out: &mut Vec<PageMapItem>) {
    let text = decode_text(bytes);
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let Ok(doc) = roxmltree::Document::parse_with_options(&text, options) else {
        return;
    };
    let Some(nav) = doc
        .root_element()
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "nav" && has_epub_type(*n, "page-list"))
    else {
        return;
    };
    let Some(ol) = nav
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "ol")
    else {
        return;
    };
    parse_page_list_ol(ol, base_dir, out);
}

fn parse_page_list_ol(ol: roxmltree::Node<'_, '_>, base_dir: &str, out: &mut Vec<PageMapItem>) {
    for li in ol
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "li")
    {
        if let Some(anchor) = li
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "a")
        {
            let label = descendant_text(anchor).unwrap_or_default();
            let href = resolve_toc_href(base_dir, anchor.attribute("href").unwrap_or_default());
            if !label.is_empty() && !href.is_empty() {
                out.push(PageMapItem { label, href });
            }
        }
        for child in li
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "ol")
        {
            parse_page_list_ol(child, base_dir, out);
        }
    }
}

fn parse_ncx_page_map(bytes: &[u8], base_dir: &str, out: &mut Vec<PageMapItem>) {
    let text = decode_text(bytes);
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let Ok(doc) = roxmltree::Document::parse_with_options(&text, options) else {
        return;
    };
    let Some(page_map) = doc
        .root_element()
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "pageMap")
    else {
        return;
    };
    parse_ncx_page_map_node(page_map, base_dir, out);
}

fn parse_ncx_page_map_node(
    node: roxmltree::Node<'_, '_>,
    base_dir: &str,
    out: &mut Vec<PageMapItem>,
) {
    for target in node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "pageTarget")
    {
        let label = child_text(target, "navLabel")
            .or_else(|| target.attribute("playLevel").map(|value| value.to_string()))
            .unwrap_or_default();
        let href = target
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "content")
            .and_then(|n| n.attribute("src"))
            .unwrap_or_default();
        let href = resolve_toc_href(base_dir, href);
        if !label.is_empty() && !href.is_empty() {
            out.push(PageMapItem { label, href });
        }
        parse_ncx_page_map_node(target, base_dir, out);
    }
}

fn child_text(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
        .and_then(descendant_text)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn descendant_text(node: roxmltree::Node<'_, '_>) -> Option<String> {
    let text: String = node
        .descendants()
        .filter(|n| n.is_text())
        .filter_map(|n| n.text())
        .collect();
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn has_epub_type(node: roxmltree::Node<'_, '_>, value: &str) -> bool {
    node.attributes().any(|attr| {
        let matches = match attr.namespace() {
            Some(uri) => {
                uri == "http://www.idpf.org/2007/ops"
                    && (attr.name() == "type" || attr.name().ends_with(":type"))
            }
            None => attr.name() == "epub:type",
        };
        matches && attr.value().split_ascii_whitespace().any(|v| v == value)
    })
}

fn split_fragment(href: &str) -> (&str, Option<&str>) {
    match href.find('#') {
        Some(index) => (&href[..index], Some(&href[index + 1..])),
        None => (href, None),
    }
}

fn resolve_toc_href(base_dir: &str, href: &str) -> String {
    let href = href.trim();
    let (path, fragment) = split_fragment(href);
    if path.is_empty() {
        return fragment.map_or_else(String::new, |fragment| format!("#{fragment}"));
    }
    let resolved = resolve_href(base_dir, path);
    match fragment {
        Some(fragment) => format!("{resolved}#{fragment}"),
        None => resolved,
    }
}

pub(crate) fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

pub(crate) fn decode_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Rewrites a stylesheet so every rule only applies inside `scope`.
///
/// Each spine document is a `<section data-spine-id="...">` in the chunk, so a
/// document's own `<style>` block has to be prefixed with that section; `html`
/// and `body` refer to the section itself, which is what the browser would style
/// when it renders the document on its own.
pub(crate) fn scope_stylesheet(css: &str, scope: &str) -> String {
    let mut out = String::with_capacity(css.len() + css.len() / 4);
    let mut rest = css;
    while let Some(open) = rest.find('{') {
        // An at-rule without a selector (`@font-face`, `@page`, `@charset`)
        // must stay as it is, and `@media`/`@supports` wrap rules that are
        // scoped individually as the scan reaches them.
        let selector = &rest[..open];
        if selector.trim_start().starts_with('@') {
            out.push_str(selector);
        } else {
            out.push_str(&scope_selector_list(selector, scope));
        }
        out.push('{');
        let Some(close) = rest[open..].find('}') else {
            out.push_str(&rest[open + 1..]);
            return out;
        };
        out.push_str(&rest[open + 1..open + close]);
        out.push('}');
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn scope_selector_list(selectors: &str, scope: &str) -> String {
    selectors
        .split(',')
        .map(|part| {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                return String::new();
            }
            let lower = trimmed.to_ascii_lowercase();
            for root in ["html", "body", ":root"] {
                if lower == root {
                    // A rule on the document root itself stays global: our base
                    // typography sets the reader's font size (and margins) on the
                    // chunk's body, and scoping `body { font-size: 75% }` onto a
                    // section would multiply the two instead of overriding.
                    return trimmed.to_string();
                }
                if lower.starts_with(root)
                    && matches!(
                        lower.as_bytes().get(root.len()),
                        Some(b' ') | Some(b'>') | Some(b'+') | Some(b'~')
                    )
                {
                    // `body p` becomes `<section> p`.
                    return format!("{scope}{}", &trimmed[root.len()..]);
                }
                if lower.starts_with(root)
                    && matches!(
                        lower.as_bytes().get(root.len()),
                        Some(b'.') | Some(b'#') | Some(b'[') | Some(b':')
                    )
                {
                    // `body.cov2` matches the section, which carries the
                    // body's own class/style attributes.
                    return format!("{scope}{}", &trimmed[root.len()..]);
                }
            }
            format!("{scope} {trimmed}")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn resolve_href(base_dir: &str, href: &str) -> String {
    cre_book::resolve_href(base_dir, href)
}

//! SVG rasterisation, inline-SVG compatibility and image caches.

use std::collections::HashMap;
use std::sync::Arc;

use percent_encoding::percent_decode_str;

use cre_book::{ResourceSource, plate::normalize_page_images};

use crate::{
    AttrName, BlitzNode, DocumentOptions, DomNode, HtmlDocument, Node, NodeKey, normalize_path,
    style::contains_ignore_ascii_case, support::font_support::FontBlob,
    support::hyperlinks::href_key,
};

/// Rasterizes an SVG document into premultiplied RGBA bytes on a white background.
///
/// When `target_width`/`target_height` are provided the intrinsic size is scaled
/// proportionally to fit inside that box. Returns `None` when the data is not a
/// valid scalable SVG document.
pub fn render_svg_image(
    data: &[u8],
    target_width: Option<u32>,
    target_height: Option<u32>,
) -> Option<(Vec<u8>, u32, u32)> {
    render_svg_scaled(
        data,
        target_width,
        target_height,
        true,
        &default_svg_fonts(),
    )
}
/// Rasterizes an SVG so it fits within `max_width` x `max_height` without ever
/// enlarging it. Used for page resources: a small icon must stay small, while a
/// cover taller than the page is scaled down to fit.
pub fn render_svg_image_fit(
    data: &[u8],
    max_width: u32,
    max_height: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    render_svg_scaled(
        data,
        Some(max_width),
        Some(max_height),
        false,
        &default_svg_fonts(),
    )
}
/// Font database used to rasterise SVG text.
///
/// `usvg` turns `<text>` into paths while parsing and reads the fonts from
/// `usvg::Options::fontdb`. A Kindle has no system fonts, so the reader's fonts
/// are registered here and every generic family is pointed at them: usvg falls
/// back to `serif` for a family it cannot find, and that fallback must not be
/// empty or a cover whose `<text font-family="Arial">` loses its title.
///
/// TODO(upstream): Blitz keeps its SVG font database private
/// (`blitz-dom/src/util.rs`, `load_system_fonts()` only), so the reader fonts
/// cannot be handed to it; if it grows an API for that, our inline-SVG
/// rasterisation below can go.
pub(crate) fn svg_font_database(fonts: &[FontBlob]) -> Arc<resvg::usvg::fontdb::Database> {
    let mut database = resvg::usvg::fontdb::Database::new();
    for font in fonts {
        database.load_font_source(resvg::usvg::fontdb::Source::Binary(font.clone()));
    }
    if database.is_empty() {
        // No reader font configured (tests, tools): use the host's fonts.
        database.load_system_fonts();
        return Arc::new(database);
    }
    let main = database
        .faces()
        .find_map(|face| face.families.first().map(|(name, _)| name.clone()));
    if let Some(family) = main {
        database.set_serif_family(&family);
        database.set_sans_serif_family(&family);
        database.set_monospace_family(&family);
        database.set_cursive_family(&family);
        database.set_fantasy_family(&family);
    }
    Arc::new(database)
}
/// The process-wide database used by the public SVG API, which has no reader
/// fonts to work with.
pub(crate) fn default_svg_fonts() -> Arc<resvg::usvg::fontdb::Database> {
    static FONTS: std::sync::OnceLock<Arc<resvg::usvg::fontdb::Database>> =
        std::sync::OnceLock::new();
    FONTS.get_or_init(|| svg_font_database(&[])).clone()
}
pub(crate) fn render_svg_scaled(
    data: &[u8],
    target_width: Option<u32>,
    target_height: Option<u32>,
    allow_upscale: bool,
    fonts: &Arc<resvg::usvg::fontdb::Database>,
) -> Option<(Vec<u8>, u32, u32)> {
    let options = resvg::usvg::Options {
        font_family: fonts
            .family_name(&resvg::usvg::fontdb::Family::Serif)
            .to_string(),
        fontdb: Arc::clone(fonts),
        ..Default::default()
    };

    let tree = resvg::usvg::Tree::from_data(data, &options).ok()?;
    let size = tree.size();
    let (src_width, src_height) = (size.width(), size.height());
    if !(src_width > 0.0 && src_height > 0.0) {
        return None;
    }

    let mut scale = match (target_width, target_height) {
        (Some(width), Some(height)) => (width as f32 / src_width).min(height as f32 / src_height),
        (Some(width), None) => width as f32 / src_width,
        (None, Some(height)) => height as f32 / src_height,
        (None, None) => 1.0,
    };
    if !allow_upscale {
        scale = scale.min(1.0);
    }
    let out_width = ((src_width * scale).round() as u32).max(1);
    let out_height = ((src_height * scale).round() as u32).max(1);

    let mut pixmap = resvg::tiny_skia::Pixmap::new(out_width, out_height)?;
    pixmap.fill(resvg::tiny_skia::Color::WHITE);
    let transform = resvg::tiny_skia::Transform::from_scale(
        out_width as f32 / src_width,
        out_height as f32 / src_height,
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    Some((pixmap.take(), out_width, out_height))
}
pub(crate) const SVG_PRESENTATION_PROPERTIES: &[&str] = &[
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stop-color",
    "stop-opacity",
    "flood-color",
    "flood-opacity",
    "lighting-color",
    "paint-order",
    "marker",
    "clip-rule",
    "shape-rendering",
    "text-rendering",
    "image-rendering",
    "color-rendering",
    "dominant-baseline",
    "text-anchor",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "letter-spacing",
    "word-spacing",
    "visibility",
    "opacity",
    "color",
];
/// Prepares the inline `<svg>` elements of one chunk for Blitz.
///
/// Blitz hands an inline `<svg>` to `usvg` as a standalone image
/// (`BaseDocument::svg_source` -> `SpecialElementData::Image`), so the drawing
/// never sees the HTML document's stylesheets: `.fil0 { fill: green }` in the
/// page `<head>` is ignored and the element keeps the SVG defaults. Rules that
/// describe painting are copied into each element, where `usvg` reads them.
///
/// `anyrender_svg`, which blitz-paint uses to paint the element, has no
/// `<pattern>` support: `usvg::Paint::Pattern` becomes `None` and its error
/// handler paints a translucent red box over the shape. Those drawings are
/// rasterized with resvg instead (which does support patterns) and put back as
/// one `<image>` inside the same `<svg>`, so the element keeps its size.
///
/// TODO(upstream): drop both halves once Blitz passes the document's cascaded
/// `fill`/`stroke` into the inline SVG and `anyrender_svg` renders patterns.
pub(crate) fn prepare_inline_svgs(
    html: &str,
    css: &str,
    width_hint: u32,
    fonts: &[FontBlob],
) -> String {
    let styled = apply_document_css_to_inline_svgs(html, &svg_presentation_rules(css));
    rasterize_unsupported_inline_svgs(&styled, width_hint, fonts)
}
/// Copies the SVG presentation rules of a document into every inline `<svg>`.
pub(crate) fn apply_document_css_to_inline_svgs(html: &str, rules: &str) -> String {
    if rules.is_empty() {
        return html.to_string();
    }
    let ranges = inline_svg_ranges(html);
    if ranges.is_empty() {
        return html.to_string();
    }
    let style = format!("<style type=\"text/css\">{rules}</style>");
    let mut out = String::with_capacity(html.len() + ranges.len() * style.len());
    let mut cursor = 0usize;
    for (start, _end) in ranges {
        let Some(open_end) = html[start..].find('>').map(|end| start + end + 1) else {
            continue;
        };
        out.push_str(&html[cursor..open_end]);
        out.push_str(&style);
        cursor = open_end;
    }
    out.push_str(&html[cursor..]);
    out
}
/// Keeps only the rules whose declarations paint SVG content, with the
/// `[data-spine-id]` scoping prefix stripped (usvg does not understand
/// attribute selectors, and inside the SVG the rules are already local).
pub(crate) fn svg_presentation_rules(css: &str) -> String {
    if !contains_ignore_ascii_case(css, "fill") && !contains_ignore_ascii_case(css, "stroke") {
        return String::new();
    }
    static RULE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static SCOPE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let rule = RULE.get_or_init(|| {
        regex::Regex::new(r"(?is)([^{}]+)\{([^{}]*)\}").expect("CSS rule regex is valid")
    });
    let scope = SCOPE.get_or_init(|| {
        regex::Regex::new(r#"(?i)\[data-spine-id\s*=\s*"[^"]*"\]\s*"#)
            .expect("CSS scope regex is valid")
    });
    let mut out = String::new();
    for captures in rule.captures_iter(css) {
        let selectors = captures[1].trim_start();
        if selectors.starts_with('@') {
            continue;
        }
        let declarations = &captures[2];
        if !svg_declarations_paint(declarations) {
            continue;
        }
        let selectors = scope.replace_all(&captures[1], "");
        out.push_str(selectors.trim());
        out.push('{');
        out.push_str(declarations);
        out.push('}');
    }
    out
}
pub(crate) fn svg_declarations_paint(declarations: &str) -> bool {
    declarations.split(';').any(|declaration| {
        let name = declaration
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        SVG_PRESENTATION_PROPERTIES.contains(&name.as_str())
    })
}
/// Byte ranges of the outermost `<svg>...</svg>` elements.
pub(crate) fn inline_svg_ranges(html: &str) -> Vec<(usize, usize)> {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut ranges = Vec::new();
    let mut cursor = 0usize;
    while let Some(pos) = lower[cursor..].find("<svg") {
        let start = cursor + pos;
        // `<svgfoo>` is not an svg element.
        if !svg_tag_boundary(bytes.get(start + 4).copied()) {
            cursor = start + 4;
            continue;
        }
        let Some(open_end) = html[start..].find('>').map(|end| start + end + 1) else {
            break;
        };
        let mut depth = 1usize;
        let mut scan = open_end;
        let mut end = html.len();
        while depth > 0 {
            let next_open = lower[scan..].find("<svg").map(|pos| scan + pos);
            let next_close = lower[scan..].find("</svg").map(|pos| scan + pos);
            match (next_open, next_close) {
                (Some(open), Some(close)) if open < close => {
                    if svg_tag_boundary(bytes.get(open + 4).copied()) {
                        depth += 1;
                    }
                    scan = open + 4;
                }
                (_, Some(close)) => {
                    depth -= 1;
                    let close_end = lower[close..]
                        .find('>')
                        .map(|end| close + end + 1)
                        .unwrap_or(html.len());
                    scan = close_end;
                    if depth == 0 {
                        end = close_end;
                    }
                }
                _ => return ranges,
            }
        }
        ranges.push((start, end));
        cursor = end;
    }
    ranges
}
pub(crate) fn svg_tag_boundary(byte: Option<u8>) -> bool {
    matches!(byte, Some(b'>') | Some(b'/')) || byte.is_some_and(|b| b.is_ascii_whitespace())
}
/// Rasterizes the inline SVG blocks that Blitz cannot draw correctly and swaps
/// the drawing for the resulting picture:
///
/// * a `<pattern>` fill, because our tiny-skia backend has no pattern shader
///   yet (anyrender parses it, we do not paint `Paint::Pattern`);
/// * `<text>`, because usvg inside Blitz reads the system font database, which
///   is empty on a device — the words would be dropped. Blocking drawings with
///   `<a>` hotspots are left as vectors when only the text is the problem, so
///   an image map keeps its links.
///
/// TODO(upstream): delete the text half once Blitz can be given the document's
/// fonts for SVG parsing (see `svg_font_database`).
pub(crate) fn rasterize_unsupported_inline_svgs(
    html: &str,
    width_hint: u32,
    fonts: &[FontBlob],
) -> String {
    let patterns = contains_ignore_ascii_case(html, "<pattern");
    let text = contains_ignore_ascii_case(html, "<text");
    if !patterns && !text {
        return html.to_string();
    }
    let ranges = inline_svg_ranges(html);
    if ranges.is_empty() {
        return html.to_string();
    }
    // Only built when something actually has to be rasterised: registering a
    // CJK font is cheap but not free, and most chunks have no such SVG.
    let mut database: Option<Arc<resvg::usvg::fontdb::Database>> = None;
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    for (start, end) in ranges {
        let block = &html[start..end];
        let pattern = contains_ignore_ascii_case(block, "<pattern") && pattern_is_referenced(block);
        let text = contains_ignore_ascii_case(block, "<text");
        if !pattern && !text {
            continue;
        }
        if text && !pattern && contains_svg_anchor(block) {
            continue;
        }
        let Some(open_end) = html[start..].find('>').map(|pos| start + pos + 1) else {
            continue;
        };
        let open_tag = &html[start..open_end];
        let Some((x, y, width, height)) = svg_view_box(open_tag) else {
            continue;
        };
        // Twice the CSS size of the drawing keeps it sharp on screen without
        // holding a full-page bitmap per picture.
        let target = (width * 2.0).clamp(240.0, width_hint.max(240) as f32 * 2.0);
        let database = database.get_or_insert_with(|| svg_font_database(fonts));
        let Some((rgba, raster_width, raster_height)) =
            render_svg_scaled(block.as_bytes(), Some(target as u32), None, true, database)
        else {
            continue;
        };
        let Some(png) = encode_png(&rgba, raster_width, raster_height) else {
            continue;
        };
        let encoded = cre_book::base64_encode(&png);
        out.push_str(&html[cursor..open_end]);
        out.push_str(&format!(
            "<image x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" \
             href=\"data:image/png;base64,{encoded}\"/></svg>"
        ));
        cursor = end;
    }
    out.push_str(&html[cursor..]);
    out
}
/// True when the drawing contains an `<a>` element (an image-map hotspot).
pub(crate) fn contains_svg_anchor(block: &str) -> bool {
    let lower = block.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut from = 0usize;
    while let Some(pos) = lower[from..].find("<a") {
        let index = from + pos + 2;
        if bytes
            .get(index)
            .is_none_or(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'>'))
        {
            return true;
        }
        from = index;
    }
    false
}
/// True when the drawing references one of its own `<pattern>` elements.
pub(crate) fn pattern_is_referenced(block: &str) -> bool {
    static PATTERN_ID: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let pattern_id = PATTERN_ID.get_or_init(|| {
        regex::Regex::new(r#"(?is)<pattern\b[^>]*\bid\s*=\s*(?:"([^"]+)"|'([^']+)')"#)
            .expect("pattern id regex is valid")
    });
    let lower = block.to_ascii_lowercase();
    pattern_id.captures_iter(block).any(|captures| {
        let id = captures
            .get(1)
            .or_else(|| captures.get(2))
            .map_or("", |id| id.as_str());
        !id.is_empty() && lower.contains(&format!("url(#{})", id.to_ascii_lowercase()))
    })
}
/// The `viewBox` of the root `<svg>` open tag.
pub(crate) fn svg_view_box(open_tag: &str) -> Option<(f32, f32, f32, f32)> {
    static VIEW_BOX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let view_box = VIEW_BOX.get_or_init(|| {
        regex::Regex::new(r#"(?i)\bviewBox\s*=\s*(?:"([^"]*)"|'([^']*)')"#)
            .expect("viewBox regex is valid")
    });
    let captures = view_box.captures(open_tag)?;
    let value = captures.get(1).or_else(|| captures.get(2))?.as_str();
    let numbers: Vec<f32> = value
        .split(|character: char| character.is_whitespace() || character == ',')
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<f32>().ok())
        .collect();
    let [x, y, width, height] = numbers.as_slice() else {
        return None;
    };
    (width.is_finite() && height.is_finite() && *width > 0.0 && *height > 0.0)
        .then_some((*x, *y, *width, *height))
}
/// The document's CSS, from its `<style>` blocks and linked stylesheets.
pub(crate) fn document_css_for_svg(html: &str, resources: &ResourceSource) -> String {
    if !contains_ignore_ascii_case(html, "<style") && resources.is_empty() {
        return String::new();
    }
    let lower = html.to_ascii_lowercase();
    let head_end = lower.find("</head").unwrap_or(lower.len());
    let head = &html[..head_end];
    let lower_head = &lower[..head_end];
    let mut css = String::new();

    let mut cursor = 0usize;
    while let Some(pos) = lower_head[cursor..].find("<style") {
        let start = cursor + pos;
        let Some(text_start) = lower_head[start..].find('>').map(|end| start + end + 1) else {
            break;
        };
        let Some(close) = lower_head[text_start..].find("</style") else {
            break;
        };
        css.push_str(&head[text_start..text_start + close]);
        css.push('\n');
        cursor = text_start + close + "</style".len();
    }

    static LINK: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static HREF: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static REL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let link = LINK
        .get_or_init(|| regex::Regex::new(r"(?is)<link\b[^>]*>").expect("link tag regex is valid"));
    let href = HREF.get_or_init(|| {
        regex::Regex::new(r#"(?is)\bhref\s*=\s*(?:"([^"]*)"|'([^']*)')"#)
            .expect("href regex is valid")
    });
    let rel = REL.get_or_init(|| {
        regex::Regex::new(r#"(?is)\brel\s*=\s*(?:"([^"]*)"|'([^']*)')"#)
            .expect("rel regex is valid")
    });
    for tag in link.find_iter(head) {
        let tag = tag.as_str();
        let Some(rel_value) = rel
            .captures(tag)
            .and_then(|captures| captures.get(1).or_else(|| captures.get(2)))
        else {
            continue;
        };
        if !rel_value
            .as_str()
            .split_ascii_whitespace()
            .any(|value| value.eq_ignore_ascii_case("stylesheet"))
        {
            continue;
        }
        let Some(href_value) = href
            .captures(tag)
            .and_then(|captures| captures.get(1).or_else(|| captures.get(2)))
        else {
            continue;
        };
        let href_value = href_value.as_str().trim();
        // EPUB chunks point at `cre://book/...`; a standalone document keeps
        // the link relative to its own directory.
        let key = if let Some(path) = href_value.strip_prefix("cre://book/") {
            normalize_path(&percent_decode_str(path).decode_utf8_lossy())
        } else if href_value.contains("://") {
            continue;
        } else {
            normalize_path(&percent_decode_str(href_value).decode_utf8_lossy())
        };
        if let Some(bytes) = resources.get(&key) {
            css.push_str(&String::from_utf8_lossy(&bytes));
            css.push('\n');
        }
    }
    css
}
/// Transparent SVG placeholders, by intrinsic size.
pub(crate) type PlaceholderCache = HashMap<(u32, u32), Arc<Vec<u8>>>;

/// Rasterizes SVG resources once, at page size, and keeps the PNGs in a
/// byte-bounded cache; also replaces oversized raster images with a size
/// placeholder (see [`ImageRaster::placeholder`]).
pub(crate) struct ImageRaster {
    max_width: u32,
    max_height: u32,
    /// Reader fonts for SVG `<text>`; see `svg_font_database`.
    svg_fonts: Arc<resvg::usvg::fontdb::Database>,
    cache: std::sync::Mutex<ImageRasterCache>,
    /// Resource keys referenced by `<img>` elements. Only those may become a
    /// placeholder: a CSS `background-image` has no other painter, so it must
    /// keep its pixels.
    content: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Keys replaced by a placeholder, with the image's real intrinsic size.
    placeheld: std::sync::Mutex<HashMap<String, (u32, u32)>>,
    /// Transparent SVG of a given intrinsic size, used as a layout placeholder.
    placeholders: std::sync::Mutex<PlaceholderCache>,
    /// Generated page-fit wrappers and the original image each stands for.
    page_fit: std::sync::Mutex<HashMap<String, cre_book::images::PageFitImage>>,
}

#[derive(Default)]
pub(crate) struct ImageRasterCache {
    entries: HashMap<String, Arc<Vec<u8>>>,
    order: std::collections::VecDeque<String>,
    bytes: usize,
    limit: usize,
}

impl ImageRaster {
    pub(crate) fn with_fonts(
        width: u32,
        height: u32,
        fonts: &[FontBlob],
        cache_bytes: usize,
    ) -> Self {
        Self {
            max_width: width.max(1),
            max_height: height.max(1),
            svg_fonts: svg_font_database(fonts),
            cache: std::sync::Mutex::new(ImageRasterCache {
                limit: cache_bytes,
                ..ImageRasterCache::default()
            }),
            content: std::sync::Mutex::new(std::collections::HashSet::new()),
            placeheld: std::sync::Mutex::new(HashMap::new()),
            placeholders: std::sync::Mutex::new(HashMap::new()),
            page_fit: std::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Notes which resources `<img>` elements reference.
    pub(crate) fn set_content_images(&self, keys: impl IntoIterator<Item = String>) {
        if let Ok(mut content) = self.content.lock() {
            content.clear();
            content.extend(keys);
        }
    }

    /// Whether this resource is an `<img>` the layout may replace with a size
    /// placeholder, i.e. one whose pixels the painter reads again.
    ///
    /// The net providers use it to read only an image header while laying a
    /// chunk out: a stylesheet, a font or a CSS `background-image` keeps its
    /// whole bytes, a content picture does not need them.
    pub(crate) fn is_content_image(&self, key: &str) -> bool {
        self.content
            .lock()
            .map(|content| content.contains(key))
            .unwrap_or(false)
    }

    /// Images the renderer paints itself from the original resource.
    pub(crate) fn placeheld_count(&self) -> usize {
        self.placeheld.lock().map(|held| held.len()).unwrap_or(0)
    }

    /// Bytes held by the page-sized SVG raster cache.
    pub(crate) fn cached_bytes(&self) -> usize {
        self.cache.lock().map(|cache| cache.bytes).unwrap_or(0)
    }

    /// Records the transparent page-fit wrappers generated at open.
    pub(crate) fn set_page_fit_images(
        &self,
        images: HashMap<String, cre_book::images::PageFitImage>,
    ) {
        if let Ok(mut page_fit) = self.page_fit.lock() {
            page_fit.extend(images);
        }
    }

    /// The original image a page-fit wrapper paints, with its real size.
    pub(crate) fn page_fit_image(&self, key: &str) -> Option<cre_book::images::PageFitImage> {
        self.page_fit.lock().ok()?.get(key).cloned()
    }

    /// The intrinsic size recorded when `key` was replaced by a placeholder.
    pub(crate) fn placeheld_size(&self, key: &str) -> Option<(u32, u32)> {
        self.placeheld.lock().ok()?.get(key).copied()
    }

    /// Replaces an oversized raster image with a transparent SVG of the same
    /// intrinsic size.
    ///
    /// Layout only needs the image's size and aspect ratio, and the placeholder
    /// declares the exact intrinsic size the raster had, so the element box is
    /// unchanged. blitz therefore holds no natural-size RGBA copy (a 1443x2048
    /// photo is 11 MB decoded) and a page with many small images stops keeping
    /// one decoded copy per image. The pixels are painted from the original
    /// resource in `super::draw_placed_images`.
    ///
    /// TODO(upstream): blitz's `NetHandler` only accepts bytes and decodes them
    /// privately (`ImageHandler::parse`), so an image's intrinsic size and its
    /// pixels cannot be supplied separately. crengine's `LVImageSource` does
    /// exactly that (declared size + row-by-row decode into the target buffer);
    /// with a similar API this placeholder/draw pair would collapse into one
    /// image source and painting would not need `PlacedImage` at all.
    pub(crate) fn placeholder(&self, key: &str, bytes: &[u8]) -> Option<Vec<u8>> {
        if bytes.is_empty() || looks_like_svg(bytes) {
            return None;
        }
        // A vector resource has already been rasterized at page size by
        // `rasterize`, so its bytes are a small PNG now; it must keep them.
        let lower = key.to_ascii_lowercase();
        if lower.ends_with(".svg") || lower.ends_with(".svgz") {
            return None;
        }
        if !self.content.lock().ok()?.contains(key) {
            return None;
        }
        let (width, height) = image_dimensions(bytes)?;
        if width == 0 || height == 0 {
            return None;
        }
        if let Ok(mut held) = self.placeheld.lock() {
            held.insert(key.to_string(), (width, height));
        }
        let mut placeholders = self.placeholders.lock().ok()?;
        if let Some(cached) = placeholders.get(&(width, height)) {
            return Some((**cached).clone());
        }
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\"></svg>"
        )
        .into_bytes();
        let svg = Arc::new(svg);
        if placeholders.len() >= 64 {
            placeholders.clear();
        }
        placeholders.insert((width, height), svg.clone());
        Some((*svg).clone())
    }

    pub(crate) fn rasterize(&self, key: &str, bytes: &[u8]) -> Option<Vec<u8>> {
        // A page-fit wrapper is already a transparent vector of the page's
        // size; rasterizing it would just cache a blank page.
        if key.starts_with("cre-page-fit-") {
            return None;
        }
        if !looks_like_svg(bytes) {
            return None;
        }
        if let Ok(cache) = self.cache.lock()
            && let Some(hit) = cache.entries.get(key)
        {
            return Some((**hit).clone());
        }
        let (rgba, width, height) = render_svg_scaled(
            bytes,
            Some(self.max_width),
            Some(self.max_height),
            false,
            &self.svg_fonts,
        )?;
        let png = encode_png(&rgba, width, height)?;
        if let Ok(mut cache) = self.cache.lock() {
            cache.bytes += png.len();
            cache.entries.insert(key.to_string(), Arc::new(png.clone()));
            cache.order.push_back(key.to_string());
            while cache.bytes > cache.limit {
                let Some(oldest) = cache.order.pop_front() else {
                    break;
                };
                if let Some(removed) = cache.entries.remove(&oldest) {
                    cache.bytes = cache.bytes.saturating_sub(removed.len());
                }
            }
        }
        Some(png)
    }
}

pub(crate) fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg"))
}

/// Intrinsic pixel size of a raster image, read from its header. The pixels are
/// not decoded (a large photo's header alone gives the layout size).
pub(crate) fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

pub(crate) fn encode_png(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(out)
}

/// Collects the images a page carries only as a size placeholder, with the
/// page-local device rectangle each one occupies.
///
/// The placeholder gave layout the image's exact intrinsic size, so the
/// element box here is the box the real image must fill. The original bytes are
/// read from `resources` (the same data `getImageDataFromPosition` returns).
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_placed_images(
    doc: &HtmlDocument,
    image_nodes: &[NodeKey],
    page_bottom: f32,
    scale: f32,
    offset_x: f32,
    offset_y: f32,
    images: &ImageRaster,
    resources: &ResourceSource,
    base_url: &str,
    out: &mut Vec<cre_paint::PlacedImage>,
) {
    let root = doc.root_element();
    for &id in image_nodes {
        place_image_node(
            doc,
            root.with(id.into_engine()),
            page_bottom,
            scale,
            offset_x,
            offset_y,
            images,
            resources,
            base_url,
            out,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn place_image_node(
    doc: &HtmlDocument,
    node: &Node,
    page_bottom: f32,
    scale: f32,
    offset_x: f32,
    offset_y: f32,
    images: &ImageRaster,
    resources: &ResourceSource,
    base_url: &str,
    out: &mut Vec<cre_paint::PlacedImage>,
) {
    let Some(src) = BlitzNode::new(node).attr(AttrName::Src) else {
        return;
    };
    {
        let resolved = if src.contains("://") {
            src.to_string()
        } else if src.starts_with('/') {
            format!("{}{}", base_url.trim_end_matches('/'), src)
        } else {
            format!("{base_url}{src}")
        };
        let (key, _) = href_key(&resolved);
        let key = key.strip_prefix("binary/").unwrap_or(&key);
        let key = resources.key_for(key);
        // A plain oversized image is a size placeholder (painted with `fill`);
        // a generated page-fit wrapper is a transparent page-sized SVG whose
        // real picture is painted inside it with `contain`.
        let placed = images
            .placeheld_size(&key)
            .and_then(|(width, height)| {
                resources
                    .get(&key)
                    .map(|bytes| (bytes, width, height, cre_paint::ImageFit::Fill))
            })
            .or_else(|| {
                // A generated key is flat (`cre-page-fit-N`), while a standalone
                // document resolves its `src` against the document's directory,
                // so the key arrives as a full file path there.
                let fit = images.page_fit_image(&key).or_else(|| {
                    key.rsplit('/')
                        .next()
                        .and_then(|name| images.page_fit_image(name))
                })?;
                let bytes = resources.get(&fit.source)?;
                Some((
                    bytes,
                    fit.width,
                    fit.height,
                    if fit.contain {
                        cre_paint::ImageFit::Contain
                    } else {
                        cre_paint::ImageFit::Fill
                    },
                ))
            });
        if let Some((bytes, intrinsic_width, intrinsic_height, fit)) = placed {
            for rect in doc.node_client_rects(node.id) {
                let top = rect.y as f32;
                let bottom = top + rect.height as f32;
                if bottom <= 0.0 || top >= page_bottom || rect.width <= 0.0 || rect.height <= 0.0 {
                    continue;
                }
                out.push(cre_paint::PlacedImage {
                    x: rect.x as f32 * scale + offset_x,
                    y: top * scale + offset_y,
                    width: rect.width as f32 * scale,
                    height: rect.height as f32 * scale,
                    intrinsic_width,
                    intrinsic_height,
                    fit,
                    bytes: bytes.clone(),
                });
            }
        }
    }
}

/// Wraps the picture-only parts of a document into page-fit plates.
///
/// Called before the document is split into chunks, so the generated
/// `cre-page-fit-N` keys are in place for every chunk and the chunk budgets see
/// the small wrapper instead of the picture.
pub(crate) fn prepare_page_images(
    body: String,
    resources: &ResourceSource,
    options: &DocumentOptions,
    svg: &Arc<ImageRaster>,
) -> String {
    let available = (
        options.width as f32 - options.page_margin * 2.0,
        options.height as f32 - options.page_margin * 2.0,
    );
    let mut page_fit = HashMap::new();
    let body = normalize_page_images(body, resources, available, &mut page_fit);
    svg.set_page_fit_images(page_fit);
    body
}

#[cfg(test)]
mod map_page_image_tests {
    use super::*;
    use crate::{MapResources, ResourceSource};

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([16, 16, 16]));
        let mut out = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80);
        encoder
            .encode(
                image.as_raw(),
                width,
                height,
                image::ExtendedColorType::Rgb8,
            )
            .expect("encode jpeg");
        out
    }

    fn book_body(src: &str) -> String {
        format!(
            "<section class=\"cre-spine\" data-spine-index=\"0\" id=\"cre-sec-1\">\
             <div class=\"fs\" id=\"k8-0-326\"><div><img src=\"{src}\" width=\"600\" \
             height=\"800\"/></div></div>\
             </section>\
             <section class=\"cre-spine\" data-spine-index=\"1\" id=\"cre-sec-2\">\
             <p>text</p></section>"
        )
    }

    fn source_with(image: Vec<u8>) -> ResourceSource {
        let mut map = HashMap::new();
        map.insert("page.jpg".to_string(), image);
        ResourceSource::map(MapResources::owned(map))
    }

    #[test]
    fn a_picture_part_becomes_a_page_fit_plate() {
        let resources = source_with(jpeg(600, 800));
        let mut page_fit = HashMap::new();
        let out = normalize_page_images(
            book_body("page.jpg"),
            &resources,
            (600.0, 800.0),
            &mut page_fit,
        );
        assert!(out.contains("src=\"cre-page-fit-0\""), "{out}");
        // The picture itself is not copied into the document any more.
        assert!(!out.contains("page.jpg"), "{out}");
        // The part's TOC anchor stays: navigation entries point at `#k8-0-326`,
        // so dropping the element would lose the page. It is re-emitted as an
        // empty anchor, because the `<div class="fs">` around it also carries
        // the book's page-box CSS.
        assert!(out.contains("<a id=\"k8-0-326\"></a>"), "{out}");
        assert!(!out.contains("class=\"fs\""), "{out}");
        // A part with text is left alone.
        assert!(out.contains("<p>text</p>"), "{out}");

        let plate = page_fit.get("cre-page-fit-0").expect("plate");
        assert_eq!(plate.source, "page.jpg");
        assert_eq!((plate.width, plate.height), (600, 800));
        assert!(
            plate.contain,
            "a plate keeps its aspect inside the page box"
        );
        // The wrapper is a generated resource, like every other resource kind:
        // the painter and the net provider read it back through `get`.
        let svg = String::from_utf8(resources.get("cre-page-fit-0").unwrap().to_vec()).unwrap();
        assert!(svg.contains("viewBox=\"0 0 600 800\""), "{svg}");
        assert!(!svg.contains("<image"), "{svg}");
    }

    #[test]
    fn an_inlined_data_uri_becomes_a_plate() {
        // A standalone HTML document can inline its pictures; the painter still
        // needs bytes under a key, so the pass decodes them once.
        let encoded = cre_book::base64_encode(&jpeg(300, 400));
        let src = format!("data:image/jpeg;base64,{encoded}");
        let resources = ResourceSource::empty();
        let mut page_fit = HashMap::new();
        let out = normalize_page_images(book_body(&src), &resources, (600.0, 800.0), &mut page_fit);
        assert!(out.contains("src=\"cre-page-fit-0\""), "{out}");
        assert!(!out.contains("base64"), "{out}");
        let plate = page_fit.get("cre-page-fit-0").expect("plate");
        assert_eq!((plate.width, plate.height), (300, 400));
        // The decoded picture is readable through the same table.
        let bytes = resources.get(&plate.source).expect("decoded picture");
        assert_eq!(image_dimensions(&bytes), Some((300, 400)));
    }

    #[test]
    fn plate_rewriting_is_idempotent() {
        let resources = source_with(jpeg(600, 800));
        let once = normalize_page_images(
            book_body("page.jpg"),
            &resources,
            (600.0, 800.0),
            &mut HashMap::new(),
        );
        let twice = normalize_page_images(
            once.clone(),
            &resources,
            (600.0, 800.0),
            &mut HashMap::new(),
        );
        assert_eq!(twice, once, "a generated plate must not be wrapped again");
    }

    #[test]
    fn a_picture_with_unknown_size_is_left_as_it_is() {
        let resources = ResourceSource::empty();
        let out = normalize_page_images(
            book_body("page.jpg"),
            &resources,
            (600.0, 800.0),
            &mut HashMap::new(),
        );
        assert_eq!(out, book_body("page.jpg"));
    }
}

#[cfg(test)]
mod inline_svg_tests {
    use super::*;
    use std::path::Path;

    use crate::{load_font_blob, svg_font_database, svg_view_box};

    #[test]
    fn only_painting_rules_are_copied_into_an_svg() {
        let css = r#"[data-spine-id="ch1"] p { margin: 0; }
[data-spine-id="ch1"] .fil0 { fill: url(#star); stroke: green; }
body { font-size: 12px; }
[data-spine-id="ch1"] .hint { color: red; }"#;
        let rules = svg_presentation_rules(css);
        assert!(rules.contains(".fil0{ fill: url(#star); stroke: green; }"));
        assert!(rules.contains(".hint{ color: red; }"));
        assert!(!rules.contains("margin"));
        assert!(!rules.contains("data-spine-id"));
    }

    #[test]
    fn svg_blocks_include_nested_svg_elements() {
        let html =
            r#"<svg viewBox="0 0 10 10"><svg viewBox="0 0 5 5"><path/></svg><path/></svg><p>x</p>"#;
        let ranges = inline_svg_ranges(html);
        assert_eq!(ranges.len(), 1);
        assert_eq!(
            &html[ranges[0].0..ranges[0].1],
            &html[..html.find("<p>").unwrap()]
        );
    }

    #[test]
    fn document_rules_are_inserted_inside_the_svg_element() {
        let html = r#"<p>text</p><svg viewBox="0 0 10 10"><rect class="fil0"/></svg>"#;
        let rules = ".fil0{fill:url(#star)}";
        let out = apply_document_css_to_inline_svgs(html, rules);
        let svg_start = out.find("<svg").unwrap();
        let style = out.find("<style type=\"text/css\">.fil0").unwrap();
        let rect = out.find("<rect").unwrap();
        assert!(svg_start < style && style < rect, "{out}");
        // Nothing outside the element is touched.
        assert!(out.starts_with("<p>text</p><svg"));
    }

    #[test]
    fn patterns_are_rasterized_and_plain_drawings_are_not() {
        let pattern = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20">
                 <defs><pattern id="p" width="10%" height="10%">
                   <rect width="5" height="5" fill="green"/>
                 </pattern></defs>
                 <rect width="20" height="20" fill="url(#p)"/></svg>"#;
        let out = rasterize_unsupported_inline_svgs(pattern, 600, &[]);
        assert!(
            out.contains("<image x=\"0\" y=\"0\" width=\"20\" height=\"20\""),
            "{out}"
        );
        assert!(out.contains("data:image/png;base64,"));
        assert!(!out.contains("<pattern"));

        let plain = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><rect width="5" height="5" fill="green"/></svg>"#;
        assert_eq!(rasterize_unsupported_inline_svgs(plain, 600, &[]), plain);

        // A `<pattern>` nobody references still paints fine as vectors.
        let unused = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><defs><pattern id="p" width="10%" height="10%"/></defs><rect width="5" height="5" fill="green"/></svg>"#;
        assert_eq!(rasterize_unsupported_inline_svgs(unused, 600, &[]), unused);
    }

    /// Inline SVG text is rasterised before Blitz parses the chunk: Blitz's own
    /// usvg has the system fonts only (none on a device), and our rasteriser
    /// has the reader's. A drawing with image-map hotspots keeps its vectors,
    /// because turning it into a picture would drop the links.
    #[test]
    fn inline_svg_text_becomes_a_picture_unless_it_has_hotspots() {
        let plain = r##"<p>x</p><svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100"><text x="10" y="50" font-size="20">Hi</text></svg><p>y</p>"##;
        let out = rasterize_unsupported_inline_svgs(plain, 600, &[]);
        assert!(
            !contains_ignore_ascii_case(&out, "<text"),
            "the text should be part of the picture: {out}"
        );
        assert!(out.contains("<image"), "{out}");
        assert!(out.contains("data:image/png;base64,"), "{out}");
        assert!(
            out.contains("<p>x</p>") && out.contains("<p>y</p>"),
            "{out}"
        );

        let map = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100"><text x="10" y="50">Hi</text><a href="chapter2"><rect width="50" height="50" fill-opacity="0"/></a></svg>"##;
        assert_eq!(
            rasterize_unsupported_inline_svgs(map, 600, &[]),
            map,
            "an image map must keep its hotspots"
        );
    }

    /// SVG `<text>` is converted to paths while parsing, using the fonts in
    /// the database we build. On a device that database has no system fonts,
    /// so the reader's font must be the one that draws the words - including
    /// when the drawing asks for a family nobody has.
    #[test]
    fn svg_text_falls_back_to_the_reader_font() {
        let font = "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf";
        let Some(blob) = load_font_blob(Path::new(font)) else {
            return;
        };
        let fonts = svg_font_database(std::slice::from_ref(&blob));
        assert_eq!(fonts.len(), 1, "only the reader font may be registered");
        assert_eq!(
            fonts.family_name(&resvg::usvg::fontdb::Family::Serif),
            "DejaVu Serif",
            "the generic families must resolve to the reader font"
        );

        // A 10x10 marker proves the drawing was rasterised; anything above its
        // 100 pixels is the text.
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="120" viewBox="0 0 300 120">
  <rect x="0" y="0" width="10" height="10" fill="#000000"/>
  <text x="10" y="80" font-size="40" font-family="No Such Family" fill="#000000">Cover</text>
</svg>"##;
        let (rgba, width, height) =
            render_svg_scaled(svg, None, None, true, &fonts).expect("rasterised");
        assert_eq!((width, height), (300, 120));
        let dark = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[0] < 128 && pixel[3] > 0)
            .count();
        assert!(
            dark > 200,
            "SVG text did not use the reader font: {dark} dark pixels (marker alone is 100)"
        );

        // Control: the same font without the generic aliases draws nothing,
        // because usvg only falls back to `serif` and that family is empty.
        let mut raw = resvg::usvg::fontdb::Database::new();
        raw.load_font_source(resvg::usvg::fontdb::Source::Binary(blob));
        let raw = Arc::new(raw);
        let (control, _, _) = render_svg_scaled(svg, None, None, true, &raw).expect("rasterised");
        let control_dark = control
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[0] < 128 && pixel[3] > 0)
            .count();
        assert_eq!(
            control_dark, 100,
            "without the generic aliases the text must be dropped (marker only)"
        );
    }

    #[test]
    fn view_box_is_read_from_the_root_open_tag_only() {
        assert_eq!(
            svg_view_box(r#"<svg viewBox="0,0 100 50" xmlns="x">"#),
            Some((0.0, 0.0, 100.0, 50.0))
        );
        assert_eq!(svg_view_box(r#"<svg width="10" height="10">"#), None);
        assert_eq!(svg_view_box(r#"<svg viewBox="0 0 0 10">"#), None);
    }
}

#[cfg(test)]
mod image_placeholder_tests {
    use super::*;

    use crate::{ChunkSource, ImageRaster};

    /// A valid RGBA PNG of the given size, all pixels transparent.
    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("png header");
            writer
                .write_image_data(&vec![0u8; (width * height * 4) as usize])
                .expect("png data");
        }
        out
    }

    #[test]
    fn oversized_content_image_becomes_a_size_placeholder() {
        let images = ImageRaster::with_fonts(
            600,
            800,
            &[],
            cre_book::memory::WIDE.image_raster_cache_bytes,
        );
        let bytes = png_bytes(1200, 1600);
        // A CSS background image has no other painter: it keeps its pixels.
        assert!(images.placeholder("background.png", &bytes).is_none());

        images.set_content_images(["photo.png".to_string()]);
        let placeholder = images
            .placeholder("photo.png", &bytes)
            .expect("oversized content image becomes a placeholder");
        let text = String::from_utf8(placeholder).expect("placeholder is SVG");
        assert!(text.contains(r#"width="1200""#), "{text}");
        assert!(text.contains(r#"height="1600""#), "{text}");
        assert_eq!(images.placeheld_size("photo.png"), Some((1200, 1600)));
    }

    #[test]
    fn chunk_html_survives_compression() {
        let html = "<p>中文 mixed with emoji 📚 and 0 bytes</p>".repeat(200);
        let source = ChunkSource::new(html.clone());
        assert_eq!(source.text_len, html.len());
        assert_eq!(source.text().expect("decompress"), html);
    }

    #[test]
    fn an_empty_page_fit_svg_keeps_the_page_size() {
        // The generated wrapper has no content; layout relies on usvg reading
        // its width/height, so a parse failure would collapse the page.
        let (rgba, width, height) = render_svg_image_fit(
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"520\" height=\"736\"></svg>",
            520,
            736,
        )
        .expect("an empty SVG with a size must parse");
        assert_eq!((width, height), (520, 736));
        assert_eq!(rgba.len(), 520 * 736 * 4);
    }

    #[cfg(test)]
    #[test]
    fn small_content_images_keep_their_intrinsic_size() {
        let images = ImageRaster::with_fonts(
            600,
            800,
            &[],
            cre_book::memory::WIDE.image_raster_cache_bytes,
        );
        images.set_content_images(["small.png".to_string()]);
        let bytes = png_bytes(300, 400);
        // The placeholder declares the raster's own size, so a small image is
        // replaced too: layout still sees 300x400.
        let placeholder = images
            .placeholder("small.png", &bytes)
            .expect("small content image becomes a placeholder");
        let text = String::from_utf8(placeholder).expect("placeholder is SVG");
        assert!(text.contains(r#"width="300""#), "{text}");
        assert!(text.contains(r#"height="400""#), "{text}");
        assert_eq!(images.placeheld_size("small.png"), Some((300, 400)));
    }
}

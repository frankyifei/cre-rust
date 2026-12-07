//! Image and SVG raster glue used by painting and the resource provider.
//!
//! This is engine-side work: it decodes and rasterizes the pixels the scene
//! only records as boxes, and it owns the raster caches (SVG pages, page-fit
//! wrappers, size placeholders). It moved out of `paint/svg.rs` so the
//! layout-engine port can place images during `paint` without depending on an
//! upper module.
//!
//! `FontBytes` is the same trait object as `support::font_support::FontBlob`
//! (the D1 alias); this module names the underlying type instead of importing
//! `support`, which keeps `engine/` free of a back-edge.

use std::collections::HashMap;
use std::sync::Arc;

use percent_encoding::percent_decode_str;

use cre_book::{ResourceSource, normalize_path};

use super::{AttrName, BlitzNode, DomNode, HtmlDocument, Node, NodeKey};

/// Shared font file bytes (identical to the upper-layer `FontBlob` alias).
pub(crate) type FontBytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

pub(crate) fn svg_font_database(fonts: &[FontBytes]) -> Arc<resvg::usvg::fontdb::Database> {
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
        fonts: &[FontBytes],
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

/// Resource key and fragment of an href, decoded and normalized.
pub(crate) fn href_key(href: &str) -> (String, Option<String>) {
    let (path, fragment) = split_toc_href(href);
    let path = if path.contains("://") {
        url::Url::parse(path)
            .map(|url| {
                percent_decode_str(url.path().trim_start_matches('/'))
                    .decode_utf8_lossy()
                    .into_owned()
            })
            .unwrap_or_else(|_| path.to_string())
    } else {
        percent_decode_str(path).decode_utf8_lossy().into_owned()
    };
    let path = normalize_path(&path);
    let fragment = fragment.map(|fragment| {
        percent_decode_str(fragment)
            .decode_utf8_lossy()
            .into_owned()
    });
    (path, fragment)
}

fn split_toc_href(href: &str) -> (&str, Option<&str>) {
    match href.find('#') {
        Some(index) => (&href[..index], Some(&href[index + 1..])),
        None => (href, None),
    }
}

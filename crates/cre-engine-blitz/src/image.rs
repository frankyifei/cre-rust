//! Blitz-side image placement for the paint pass (the neutral raster glue
//! lives in `cre-engine-api`).

use cre_book::ResourceSource;

use super::{
    AttrName, BlitzNode, DomNode, HtmlDocument, ImageRaster, Node, NodeKey, NodeKeyEngine, href_key,
};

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

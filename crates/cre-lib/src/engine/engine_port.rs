//! The layout-engine port (Phase 5).
//!
//! Upper layers reach the engine only through [`LayoutEngine`] and its
//! `ActiveEngine` selection. Each method body is moved from its old place
//! unchanged so the golden master proves behaviour is preserved.
//!
//! `LayoutRequest` deliberately carries primitives, engine types and external
//! crate types only. A request field naming a crate-root type would make
//! `engine/` depend on the root module, which depends on `engine/`; deslop
//! reports that as a module cycle, and the struct would not survive the
//! deferred crate split (D2) either.

use std::sync::Arc;

use super::{ImageRaster, NodeKey, Scene};

/// Fetches a document's resources for the layout engine.
///
/// Neutral protocol: the engine asks for a resolved URL and receives the
/// bytes (or an error message). The Blitz adapter wraps this into the
/// engine's own callback-based provider, so the containers (`cre-lib`) never
/// implement an engine trait.
pub(crate) trait NetProvider: Send + Sync + 'static {
    fn fetch(&self, url: &url::Url) -> Result<Arc<[u8]>, String>;

    /// Whether this provider never delivers resources (the engine must not
    /// wait on it).
    fn is_noop(&self) -> bool {
        false
    }
}

/// One page's paint geometry: everything `paint` needs that is not the
/// document itself. Offsets are device pixels; `scale` is applied by the
/// engine's scene recorder.
pub(crate) struct PaintRequest<'a> {
    pub(crate) scale: f64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) offset_x: u32,
    pub(crate) offset_y: u32,
    /// Ids of the chunk's `<img>` elements, in document order.
    pub(crate) image_nodes: &'a [NodeKey],
    /// Paint bottom of the page's chunk slice, in chunk CSS pixels.
    pub(crate) image_page_bottom: f32,
    pub(crate) image_scale: f32,
    pub(crate) image_offset_x: f32,
    pub(crate) image_offset_y: f32,
    pub(crate) images: &'a ImageRaster,
    pub(crate) resources: &'a cre_book::ResourceSource,
    pub(crate) base_url: &'a str,
    /// Filled with the pictures placed on this page.
    pub(crate) placed: &'a mut Vec<cre_paint::PlacedImage>,
}

/// Page margins as the reader configured them, without the upper-layer type.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MarginRequest {
    pub(crate) left: f32,
    pub(crate) top: f32,
    pub(crate) right: f32,
    pub(crate) bottom: f32,
    /// The reader configured the margins, so they replace the padding the
    /// format generator baked into the chunk.
    pub(crate) explicit: bool,
}

/// Everything one chunk's parse needs.
pub(crate) struct LayoutRequest<'a> {
    pub(crate) html: &'a str,
    pub(crate) base_url: &'a str,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) page_margin: f32,
    pub(crate) font_size: f32,
    pub(crate) viewport_scale: f32,
    pub(crate) embedded_styles_enabled: bool,
    pub(crate) stylesheet: Option<&'a str>,
    pub(crate) margins: MarginRequest,
    /// The reader font with an OpenType MATH table, when the chunk has math.
    /// Reader fonts, for MathML metrics (the math rewrite runs in the
    /// adapter).
    pub(crate) fonts: &'a [super::image::FontBytes],
    pub(crate) net: Arc<dyn NetProvider>,
}

pub(crate) trait LayoutEngine {
    /// The laid-out document type the upper layers hold in `ActiveChunk`.
    type Doc;

    /// The engine's reusable font context (D1): opaque to the upper layers,
    /// which build it once from the reader's font files, clone the handle for
    /// workers and drop it with the document. The adapter owns how fonts are
    /// registered and resolved.
    type Fonts: Clone + Send + Sync + 'static;

    /// Builds the engine's font context from the reader's font files.
    fn create_fonts(
        fonts: &[super::image::FontBytes],
        preferred_family: Option<&str>,
    ) -> Self::Fonts;

    /// Parses one chunk and settles its layout.
    fn create(request: &LayoutRequest<'_>, fonts: &Self::Fonts) -> Self::Doc;

    /// Runs the engine's message/layout stabilization loop after parsing.
    ///
    /// Blitz reports pending layout work (images, fonts, generated content)
    /// through `handle_messages`; re-resolving until messages stop is what
    /// makes the first paint exact.
    fn settle(doc: &mut Self::Doc);

    /// Scrolls the document to a page's top, so the scene records page-local
    /// geometry.
    fn scroll(doc: &mut Self::Doc, y: f64);

    /// Records one page's paint commands into `scene`.
    fn paint(doc: &mut Self::Doc, request: &mut PaintRequest<'_>, scene: &mut Scene);
}

#[cfg(not(feature = "engine-blitz"))]
compile_error!("exactly one engine feature must be enabled: engine-blitz");

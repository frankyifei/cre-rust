//! The layout-engine port (Phase 5).
//!
//! Upper layers reach the engine only through [`LayoutEngine`] and its
//! `ActiveEngine` selection. Each method body is moved from its old place
//! unchanged so the engine contract tests prove behaviour is preserved.
//!
//! `LayoutRequest` deliberately carries primitives, engine types and external
//! crate types only. A request field naming a crate-root type would make
//! `engine/` depend on the root module, which depends on `engine/`; deslop
//! reports that as a module cycle, and the struct would not survive the
//! deferred crate split (D2) either.

use std::sync::Arc;

use crate::image::ImageRaster;
use crate::{NodeKey, Scene};

/// Fetches a document's resources for the layout engine.
///
/// Neutral protocol: the engine asks for a resolved URL and receives the
/// bytes (or an error message). The Blitz adapter wraps this into the
/// engine's own callback-based provider, so the containers (`cre-lib`) never
/// implement an engine trait.
pub trait NetProvider: Send + Sync + 'static {
    fn fetch(&self, url: &url::Url) -> Result<Arc<[u8]>, String>;

    /// Whether this provider never delivers resources (the engine must not
    /// wait on it).
    fn is_noop(&self) -> bool {
        false
    }
}

/// One page's paint geometry: everything `paint` needs that is not the
/// document itself. Offsets are device pixels; `visual_zoom` is an extra zoom
/// applied on top of the layout scale the engine reads from the document
/// viewport.
pub struct PaintRequest<'a> {
    pub visual_zoom: f64,
    pub width: u32,
    pub height: u32,
    pub offset_x: u32,
    pub offset_y: u32,
    /// Ids of the chunk's `<img>` elements, in document order.
    pub image_nodes: &'a [NodeKey],
    /// Paint bottom of the page's chunk slice, in chunk CSS pixels.
    pub image_page_bottom: f32,
    pub image_scale: f32,
    pub image_offset_x: f32,
    pub image_offset_y: f32,
    pub images: &'a ImageRaster,
    pub resources: &'a cre_book::ResourceSource,
    pub base_url: &'a str,
    /// Filled with the pictures placed on this page.
    pub placed: &'a mut Vec<cre_paint::PlacedImage>,
}

/// Page margins as the reader configured them, without the upper-layer type.
#[derive(Clone, Copy, Debug)]
pub struct MarginRequest {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    /// The reader configured the margins, so they replace the padding the
    /// format generator baked into the chunk.
    pub explicit: bool,
}

/// Everything one chunk's parse needs.
pub struct LayoutRequest<'a> {
    pub html: &'a str,
    pub base_url: &'a str,
    pub width: u32,
    pub height: u32,
    pub page_margin: f32,
    pub font_size: f32,
    pub viewport_scale: f32,
    pub embedded_styles_enabled: bool,
    pub stylesheet: Option<&'a str>,
    pub margins: MarginRequest,
    /// The reader font with an OpenType MATH table, when the chunk has math.
    /// Reader fonts, for MathML metrics (the math rewrite runs in the
    /// adapter).
    pub fonts: &'a [crate::image::FontBytes],
    pub net: Arc<dyn NetProvider>,
}

pub trait LayoutEngine {
    /// The laid-out document type the upper layers hold in `ActiveChunk`.
    type Doc;

    /// The engine's reusable font context (D1): opaque to the upper layers,
    /// which build it once from the reader's font files, clone the handle for
    /// workers and drop it with the document. The adapter owns how fonts are
    /// registered and resolved.
    type Fonts: Clone + Send + Sync + 'static;

    /// Builds the engine's font context from the reader's font files.
    fn create_fonts(
        fonts: &[crate::image::FontBytes],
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

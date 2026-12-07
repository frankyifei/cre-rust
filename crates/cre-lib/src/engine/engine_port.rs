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

use super::{FontContext, NetProvider};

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
    pub(crate) math_font: Option<cre_mathml::MathFont>,
    pub(crate) net: Arc<dyn NetProvider>,
    pub(crate) font_context: Arc<FontContext>,
}

pub(crate) trait LayoutEngine {
    /// The laid-out document type the upper layers hold in `ActiveChunk`.
    type Doc;

    /// Parses one chunk and settles its layout.
    fn create(request: &LayoutRequest<'_>) -> Self::Doc;

    /// Runs the engine's message/layout stabilization loop after parsing.
    ///
    /// Blitz reports pending layout work (images, fonts, generated content)
    /// through `handle_messages`; re-resolving until messages stop is what
    /// makes the first paint exact.
    fn settle(doc: &mut Self::Doc);
}

#[cfg(not(feature = "engine-blitz"))]
compile_error!("exactly one engine feature must be enabled: engine-blitz");

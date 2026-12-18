//! The engine seam: the one module that names the active engine.
//!
//! The neutral half of the seam - the ports and the values they exchange -
//! lives in `cre-engine-api`; the Blitz adapter lives in `cre-engine-blitz`
//! and is pulled in by the `engine-blitz` feature. This module re-exports the
//! API under the names the upper layers use and selects the active engine, so
//! replacing an engine changes this module's alias and the feature, nothing
//! else.

pub(crate) use cre_engine_api::image::{
    ImageRaster, default_svg_fonts, href_key, render_svg_scaled,
};
pub(crate) use cre_engine_api::page_geometry;
pub(crate) use cre_engine_api::{
    AttrName, DomNode, DomRead, InlineLine, InlineRead, LayoutEngine, LayoutRequest, MarginRequest,
    NetProvider, NodeKey, PaintRequest, Scene, SelectorHandle, Tag, TextQuery,
};
// Read by the test-only second engine and contracts; the product never names
// them.
#[cfg(test)]
pub(crate) use cre_engine_api::{
    DomRect, FontBytes, RenderCommand, TextPiece, encode_png, image_dimensions, svg_font_database,
};

/// The engine the upper layers are built against (selected by a Cargo
/// feature, `engine-blitz` by default).
#[cfg(feature = "engine-blitz")]
pub(crate) use cre_engine_blitz::BlitzEngine as ActiveEngine;

/// The active engine's laid-out document, as the upper layers name it.
#[cfg(feature = "engine-blitz")]
pub(crate) type EngineDoc = <ActiveEngine as LayoutEngine>::Doc;

/// The active engine's opaque font handle.
#[cfg(feature = "engine-blitz")]
pub(crate) type EngineFonts = <ActiveEngine as LayoutEngine>::Fonts;

#[cfg(not(feature = "engine-blitz"))]
compile_error!("exactly one engine feature must be enabled: engine-blitz");

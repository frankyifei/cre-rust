//! The engine seam: the one module that names the external HTML/CSS/layout,
//! text-shaping and paint-command crates.
//!
//! Everything else in `cre-lib` reaches these items through this module (or
//! the crate prelude, which re-exports it), so upgrading, forking or replacing
//! the engine starts here instead of being an import hunt across the crate.
//! When a replacement for an item is not a drop-in, put a small adapter in
//! this module rather than changing the call sites.
//!
//! The surface must keep the contract documented in `docs/REFACTOR_PLAN.md`
//! section 7: chunk HTML in; line/content boxes, text positions and paint
//! commands out; a per-block source-node map for visible navigation
//! (`TextLayout::source_nodes`); stable node identity for XPointers; and the
//! residency and latency characteristics the chunk planner calibrates
//! against. CI enforces the boundary with `cargo tree` checks: only this crate
//! (via this module) may depend on the engine crates, and `cre-paint` must not.

mod blitz;
mod dom_port;
mod engine_port;
mod ids;
pub(crate) mod image;
mod ink;
mod inline;
mod math_measure;
pub(crate) mod mathml;
mod tags;
mod text_query;

pub(crate) use blitz::css_page_geometry;
pub(crate) use dom_port::{AttrName, BlitzNode, DomNode, DomRead, SelectorHandle};
// Read by the test-only second engine (Phase 6); the product never names them.
#[cfg(test)]
pub(crate) use dom_port::DomRect;
pub(crate) use engine_port::{LayoutEngine, LayoutRequest, MarginRequest, PaintRequest};
#[cfg(test)]
pub(crate) use image::FontBytes;
pub(crate) use image::{
    ImageRaster, collect_placed_images, default_svg_fonts, encode_png, href_key, render_svg_scaled,
    svg_font_database,
};
pub(crate) use ink::{font_ink, glyph_bounds};
#[cfg(test)]
pub(crate) use inline::TextPiece;
pub(crate) use inline::{InlineLine, InlineRead};
pub(crate) use math_measure::fit_stretched_fences;
pub(crate) use text_query::TextQuery;

/// The engine the upper layers are built against (selected by a Cargo
/// feature, `engine-blitz` by default).
#[cfg(feature = "engine-blitz")]
pub(crate) type ActiveEngine = blitz::BlitzEngine;

/// The active engine's laid-out document, as the upper layers name it.
#[cfg(feature = "engine-blitz")]
pub(crate) type EngineDoc = <ActiveEngine as LayoutEngine>::Doc;

/// The active engine's opaque font handle.
#[cfg(feature = "engine-blitz")]
pub(crate) type EngineFonts = <ActiveEngine as LayoutEngine>::Fonts;

pub(crate) use ids::NodeKey;
pub(crate) use tags::{Tag, element_is_tag};

// Layout engine (HTML parsing, CSS, line boxes).
pub(crate) use blitz_dom::{
    DocumentConfig, ElementData, LocalName, Node, NodeId, Point, QualName, SelectorList,
    StyleThreading, local_name, ns,
};
pub(crate) use blitz_html::HtmlDocument;
pub(crate) use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request};
pub(crate) use blitz_traits::shell::{ColorScheme, Viewport};

// Text shaping and fonts.
pub(crate) use parley::FontContext;
pub(crate) use parley::FontData;
pub(crate) use parley::editing::{Cursor, Selection as ParleySelection};
pub(crate) use parley::fontique::{
    Blob, Collection, CollectionOptions, FamilyId, GenericFamily, SourceCache,
};
pub(crate) use parley::layout::{Affinity, Cluster, PositionedLayoutItem};

// Paint commands (the scene command list handed to `cre-paint`).
pub(crate) use anyrender::Scene;
pub(crate) use blitz_paint::paint_scene;

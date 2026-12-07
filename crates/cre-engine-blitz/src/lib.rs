//! The Blitz adapter: the only crate that depends on `blitz-*` or `parley`.
//!
//! It implements the neutral ports of `cre-engine-api` - `DomRead`/`DomNode`,
//! `InlineRead`, `TextQuery` and `LayoutEngine` - for a Blitz `HtmlDocument`,
//! owns the chunk preprocessing pipeline, MathML translation, fence
//! measurement and Blitz-specific image placement, and bridges the neutral
//! resource provider into Blitz's callback API.

mod blitz;
mod dom;
mod ids_ext;
mod image;
mod ink;
mod inline;
mod math_measure;
mod mathml;
mod text_query;

use std::ops::{Deref, DerefMut};

pub use cre_engine_api::image::{ImageRaster, href_key};
pub use cre_engine_api::{
    AttrName, DomNode, DomRead, DomRect, FontBlob, FontBytes, InlineLine, InlineRead, LayoutEngine,
    LayoutRequest, MarginRequest, NetProvider, NodeKey, PaintRequest, Scene, SelectorHandle, Tag,
    TextPiece, TextQuery,
};

pub use blitz::BlitzEngine;

use blitz_dom::{
    DocumentConfig, ElementData, LocalName, Node, NodeId, Point, QualName, SelectorList,
    StyleThreading, local_name, ns,
};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};

use parley::FontContext;
use parley::FontData;
use parley::editing::{Cursor, Selection as ParleySelection};
use parley::fontique::{Blob, Collection, CollectionOptions, FamilyId, GenericFamily, SourceCache};
use parley::layout::{Affinity, Cluster, PositionedLayoutItem};

use blitz_paint::paint_scene;

pub(crate) use cre_engine_api::page_geometry;

use dom::{BlitzNode, element_is_tag};
use ids_ext::NodeKeyEngine;
use image::collect_placed_images;
use ink::{font_ink, glyph_bounds};
use math_measure::fit_stretched_fences;

/// The adapter's laid-out Blitz document.
///
/// A local wrapper is what lets this crate implement the neutral ports for
/// Blitz's `HtmlDocument` (the orphan rule), and it keeps the engine type out
/// of every upstream signature.
pub struct BlitzDocument(pub(crate) HtmlDocument);

impl Deref for BlitzDocument {
    type Target = HtmlDocument;

    fn deref(&self) -> &HtmlDocument {
        &self.0
    }
}

impl DerefMut for BlitzDocument {
    fn deref_mut(&mut self) -> &mut HtmlDocument {
        &mut self.0
    }
}

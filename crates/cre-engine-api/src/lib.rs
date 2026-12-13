//! The neutral engine API: the values and traits every layout engine speaks.
//!
//! Nothing here names Blitz or parley; the paint-command list (`anyrender`'s
//! `Scene`) is the one shared drawing interface. The exchange types the
//! requests borrow (`cre_book::ResourceSource`, `cre_paint::PlacedImage`) are
//! format- and raster-layer types, not engine types.
//!
//! The Blitz adapter lives in `cre-engine-blitz`; `cre-lib` selects one
//! engine crate through its `engine-blitz` feature and otherwise only sees
//! this API.

mod dom_port;
mod engine_port;
mod ids;
pub mod image;
mod inline;
mod page;
mod tags;
mod text_query;

pub use dom_port::{AttrName, DomNode, DomRead, DomRect, SelectorHandle};
pub use engine_port::{LayoutEngine, LayoutRequest, MarginRequest, NetProvider, PaintRequest};
pub use ids::NodeKey;
pub use image::{
    FontBlob, FontBytes, ImageRaster, default_svg_fonts, encode_png, href_key, image_dimensions,
    looks_like_svg, render_svg_scaled, svg_font_database,
};
pub use inline::{InlineLine, InlineRead, TextPiece};
pub use page::page_geometry;
pub use tags::Tag;
pub use text_query::TextQuery;

pub use anyrender::Scene;
pub use anyrender::recording::RenderCommand;

//! The read-only DOM port.
//!
//! Upper layers read a laid-out chunk through [`DomRead`] and a [`DomNode`]
//! handle instead of Blitz's `Node`. The handle shape is deliberate: today's
//! code resolves a node once (`root.with(id)`) and then makes several cheap
//! field reads; a key-per-call interface would add a node-table lookup to each
//! read. `BlitzNode` is a `Copy` wrapper around the same `&Node`, so it has the
//! same pointer hops and the compiler can inline it away.
//!
//! The trait is deliberately not dyn-compatible (`children` returns
//! `impl Iterator`): the port is statically dispatched and monomorphized once,
//! per the plan's zero-cost rule.
//!
//! Methods are added when a migrated caller needs them, not up front.

use crate::NodeKey;
use crate::Tag;

/// A layout rectangle in CSS pixels, matching the engine's coordinate space.
///
/// Kept as the engine reports it (`f64`) so callers keep their exact casts; the
/// port does not change numeric behaviour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DomRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Attribute local names the upper layers ask for.
///
/// Attribute names are compared as strings here, exactly as `node_attr` did
/// before the port: `data-*` names are not in the static atom set, and the
/// lookup is not hot enough to justify a per-name atom cache. Extend this only
/// with names a caller really reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttrName {
    Class,
    DataDisplay,
    DataSpineHref,
    DataSpineIndex,
    DataSpineNonlinear,
    Href,
    Id,
    Name,
    Src,
    Style,
}

impl AttrName {
    pub fn as_str(self) -> &'static str {
        match self {
            AttrName::Class => "class",
            AttrName::DataDisplay => "data-display",
            AttrName::DataSpineHref => "data-spine-href",
            AttrName::DataSpineIndex => "data-spine-index",
            AttrName::DataSpineNonlinear => "data-spine-nonlinear",
            AttrName::Href => "href",
            AttrName::Id => "id",
            AttrName::Name => "name",
            AttrName::Src => "src",
            AttrName::Style => "style",
        }
    }
}

/// A selector list parsed by the engine, opaque to the upper layers.
///
/// The engine stores its own selector representation and downcasts it again;
/// the port only moves the handle around.
pub struct SelectorHandle(Box<dyn std::any::Any>);

impl SelectorHandle {
    /// Wraps one engine's parsed selector representation.
    pub fn new<T: std::any::Any>(selector: T) -> Self {
        Self(Box::new(selector))
    }

    /// The wrapped representation, for the engine that created it.
    pub fn downcast_ref<T: std::any::Any>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }
}

/// Read access to a laid-out document: its root, any node by key, and the
/// document-level queries callers need.
pub trait DomRead {
    type Node<'a>: DomNode<'a>
    where
        Self: 'a;

    fn root(&self) -> Self::Node<'_>;
    fn node(&self, key: NodeKey) -> Self::Node<'_>;
    fn client_rect(&self, key: NodeKey) -> Option<DomRect>;
    fn client_rects(&self, key: NodeKey) -> Vec<DomRect>;
    /// Parses a selector list in the document's URL context.
    fn parse_selector(&self, text: &str) -> Option<SelectorHandle>;
}

/// One node handle. `Copy`, cheap to pass, and the only way upper layers read
/// node state.
pub trait DomNode<'a>: Copy {
    fn key(self) -> NodeKey;
    fn parent(self) -> Option<Self>;
    /// Child nodes in document order, lazily (no `Box`, no `Vec`).
    fn children(self) -> impl Iterator<Item = Self> + 'a;
    /// Number of children in layout order (anonymous boxes included).
    fn layout_children_len(self) -> usize;
    /// Child number `index` in layout order.
    fn layout_child(self, index: usize) -> Option<Self>;
    fn is_element(self) -> bool;
    fn is_text_node(self) -> bool;
    fn is_anonymous(self) -> bool;
    fn is_tag(self, tag: Tag) -> bool;
    /// The element's tag name, when it is an element.
    fn tag_name(self) -> Option<&'a str>;
    /// The nearest ancestor whose element owns an inline layout.
    fn inline_root(self) -> Option<Self>;
    fn attr(self, name: AttrName) -> Option<&'a str>;
    /// A text node's content.
    fn text(self) -> Option<&'a str>;
    /// The block's inline-layout text, when it has one.
    fn inline_text(self) -> Option<&'a str>;
    /// Top and bottom of the element's box (padding and border included), when
    /// it has a non-empty layout box.
    fn box_vertical_bounds(self) -> Option<(f32, f32)>;
    fn matches_selector(self, selector: &SelectorHandle) -> bool;
    fn outer_html(self) -> String;
}

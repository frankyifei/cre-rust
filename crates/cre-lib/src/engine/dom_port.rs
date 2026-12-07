//! The read-only DOM port (Phase 2).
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

use super::{HtmlDocument, Node, SelectorList};
use crate::{NodeKey, Tag};

/// A layout rectangle in CSS pixels, matching the engine's coordinate space.
///
/// Kept as the engine reports it (`f64`) so callers keep their exact casts; the
/// port does not change numeric behaviour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DomRect {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

/// Attribute local names the upper layers ask for.
///
/// Attribute names are compared as strings here, exactly as `node_attr` did
/// before the port: `data-*` names are not in the static atom set, and the
/// lookup is not hot enough to justify a per-name atom cache. Extend this only
/// with names a caller really reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AttrName {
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
    fn as_str(self) -> &'static str {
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
pub(crate) struct SelectorHandle(pub(super) SelectorList);

/// Read access to a laid-out document: its root, any node by key, and the
/// document-level queries callers need.
pub(crate) trait DomRead {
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
pub(crate) trait DomNode<'a>: Copy {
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
    /// The block's inline layout, when it has one (Phase 3 turns this into an
    /// engine-neutral line accessor).
    fn text_layout(self) -> Option<&'a super::TextLayout>;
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

/// The Blitz implementation: a `Copy` wrapper around the engine node.
#[derive(Clone, Copy)]
pub(crate) struct BlitzNode<'a>(&'a Node);

impl<'a> BlitzNode<'a> {
    #[inline(always)]
    pub(crate) fn new(node: &'a Node) -> Self {
        Self(node)
    }
}

impl<'a> DomNode<'a> for BlitzNode<'a> {
    #[inline(always)]
    fn key(self) -> NodeKey {
        NodeKey::from_engine(self.0.id)
    }

    #[inline(always)]
    fn parent(self) -> Option<Self> {
        self.0.parent.map(|id| BlitzNode(self.0.with(id)))
    }

    fn children(self) -> impl Iterator<Item = Self> + 'a {
        self.0
            .children
            .iter()
            .map(move |id| BlitzNode(self.0.with(*id)))
    }

    fn layout_children_len(self) -> usize {
        self.0
            .layout_children
            .borrow()
            .as_ref()
            .map_or(0, |ids| ids.len())
    }

    fn layout_child(self, index: usize) -> Option<Self> {
        let ids = self.0.layout_children.borrow();
        let id = *(*ids).as_ref()?.get(index)?;
        Some(BlitzNode(self.0.with(id)))
    }

    #[inline(always)]
    fn is_element(self) -> bool {
        self.0.is_element()
    }

    #[inline(always)]
    fn is_text_node(self) -> bool {
        self.0.is_text_node()
    }

    #[inline(always)]
    fn is_anonymous(self) -> bool {
        self.0.is_anonymous()
    }

    #[inline(always)]
    fn tag_name(self) -> Option<&'a str> {
        self.0
            .element_data()
            .map(|element| element.name.local.as_ref())
    }

    #[inline(always)]
    fn inline_root(self) -> Option<Self> {
        self.0.inline_root_ancestor().map(BlitzNode)
    }

    #[inline(always)]
    fn text_layout(self) -> Option<&'a super::TextLayout> {
        self.0.element_data()?.inline_layout_data.as_deref()
    }

    #[inline(always)]
    fn is_tag(self, tag: Tag) -> bool {
        self.0
            .element_data()
            .is_some_and(|element| super::element_is_tag(element, tag))
    }

    fn attr(self, name: AttrName) -> Option<&'a str> {
        let element = self.0.element_data()?;
        let wanted = name.as_str();
        element
            .attrs()
            .iter()
            .find(|attr| {
                let local: &str = attr.name.local.as_ref();
                local == wanted
            })
            .map(|attr| attr.value.as_str())
    }

    #[inline(always)]
    fn text(self) -> Option<&'a str> {
        self.0.text_data().map(|data| data.content.as_str())
    }

    #[inline(always)]
    fn inline_text(self) -> Option<&'a str> {
        self.0
            .element_data()?
            .inline_layout_data
            .as_ref()
            .map(|layout| layout.text.as_str())
    }

    fn box_vertical_bounds(self) -> Option<(f32, f32)> {
        self.0.element_data()?;
        let layout = self.0.unrounded_layout();
        let height = layout.size.height;
        if !(layout.size.width > 0.0 && height > 0.0) {
            return None;
        }
        let inset = layout.padding + layout.border;
        let origin = self.0.absolute_position(inset.left, inset.top);
        Some((origin.y, origin.y + height))
    }

    fn matches_selector(self, selector: &SelectorHandle) -> bool {
        self.0.matches_selector_raw(&selector.0)
    }

    fn outer_html(self) -> String {
        self.0.outer_html()
    }
}

impl DomRead for HtmlDocument {
    type Node<'a>
        = BlitzNode<'a>
    where
        Self: 'a;

    #[inline(always)]
    fn root(&self) -> Self::Node<'_> {
        BlitzNode::new(self.root_element())
    }

    #[inline(always)]
    fn node(&self, key: NodeKey) -> Self::Node<'_> {
        BlitzNode::new(self.root_element().with(key.into_engine()))
    }

    fn client_rect(&self, key: NodeKey) -> Option<DomRect> {
        self.get_client_bounding_rect(key.into_engine())
            .map(|rect| DomRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            })
    }

    fn client_rects(&self, key: NodeKey) -> Vec<DomRect> {
        self.node_client_rects(key.into_engine())
            .into_iter()
            .map(|rect| DomRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            })
            .collect()
    }

    fn parse_selector(&self, text: &str) -> Option<SelectorHandle> {
        self.try_parse_selector_list(text).ok().map(SelectorHandle)
    }
}

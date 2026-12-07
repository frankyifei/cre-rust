//! The Blitz implementation of the DOM read port.

use super::{
    AttrName, DomNode, DomRead, DomRect, ElementData, Node, NodeKey, NodeKeyEngine, SelectorHandle,
    SelectorList, Tag, local_name,
};

/// Neutral tag comparison over a Blitz element, keeping the atom comparison
/// (`local == local_name!("img")`), which is a pointer compare.
pub(crate) fn element_is_tag(element: &ElementData, tag: Tag) -> bool {
    match tag {
        Tag::A => element.name.local == local_name!("a"),
        Tag::Body => element.name.local == local_name!("body"),
        Tag::Canvas => element.name.local == local_name!("canvas"),
        Tag::Embed => element.name.local == local_name!("embed"),
        Tag::Img => element.name.local == local_name!("img"),
        Tag::Object => element.name.local == local_name!("object"),
        Tag::Span => element.name.local == local_name!("span"),
        Tag::Style => element.name.local == local_name!("style"),
        Tag::Svg => element.name.local == local_name!("svg"),
        Tag::Video => element.name.local == local_name!("video"),
    }
}

/// The Blitz implementation: a `Copy` wrapper around the engine node.
#[derive(Clone, Copy)]
pub struct BlitzNode<'a>(pub(crate) &'a Node);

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

    #[inline]
    fn children(self) -> impl Iterator<Item = Self> + 'a {
        self.0
            .children
            .iter()
            .map(move |id| BlitzNode(self.0.with(*id)))
    }

    #[inline]
    fn layout_children_len(self) -> usize {
        self.0
            .layout_children
            .borrow()
            .as_ref()
            .map_or(0, |ids| ids.len())
    }

    #[inline]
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
    fn is_tag(self, tag: Tag) -> bool {
        self.0
            .element_data()
            .is_some_and(|element| element_is_tag(element, tag))
    }

    #[inline]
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

    #[inline]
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

    #[inline]
    fn matches_selector(self, selector: &SelectorHandle) -> bool {
        let Some(selector) = selector.downcast_ref::<SelectorList>() else {
            return false;
        };
        self.0.matches_selector_raw(selector)
    }

    #[inline]
    fn outer_html(self) -> String {
        self.0.outer_html()
    }
}

impl DomRead for super::BlitzDocument {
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

    #[inline]
    fn client_rect(&self, key: NodeKey) -> Option<DomRect> {
        self.get_client_bounding_rect(key.into_engine())
            .map(|rect| DomRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            })
    }

    #[inline]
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

    #[inline]
    fn parse_selector(&self, text: &str) -> Option<SelectorHandle> {
        self.try_parse_selector_list(text)
            .ok()
            .map(SelectorHandle::new)
    }
}

//! Neutral tag comparisons for the DOM touch points.
//!
//! Upper layers ask "is this an `<img>` / `<span>` / ...?" with [`Tag`]. The
//! match below keeps Blitz's atom comparison (`local == local_name!("img")`),
//! which is a string-cache pointer compare, not a string compare; a replacement
//! engine only has to implement this one function.
//!
//! Only the tags the code actually compares are listed: the replaced-element
//! set, the generated MathML spans, collected `<style>` blocks and links.

use super::{ElementData, local_name};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tag {
    A,
    Body,
    Canvas,
    Embed,
    Img,
    Object,
    Span,
    Style,
    Svg,
    Video,
}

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

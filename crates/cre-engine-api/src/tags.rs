//! Neutral tag comparisons for the DOM touch points.
//!
//! Upper layers ask "is this an `<img>` / `<span>` / ...?" with [`Tag`]. Only
//! the tags the code actually compares are listed: the replaced-element set,
//! the generated MathML spans, collected `<style>` blocks and links.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tag {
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

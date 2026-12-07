//! Page geometry shared by every engine.

/// Page height in CSS pixels, that height as `f32`, and the page margin in
/// CSS pixels, for a device viewport of `width` x `height` at `viewport_scale`
/// with a `page_margin` in device pixels.
///
/// This is exactly the logical size Blitz's viewport computes (physical size
/// divided by the scale) and was called `css_page_geometry` while the engine
/// adapter owned it; the arithmetic is pure.
pub fn page_geometry(
    width: u32,
    height: u32,
    viewport_scale: f32,
    page_margin: f32,
) -> (u32, f32, f32) {
    let _ = width;
    let css_height = (height as f32 / viewport_scale).max(1.0);
    let css_margin = page_margin / viewport_scale;
    (css_height as u32, css_height, css_margin)
}

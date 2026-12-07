//! Blitz implementation of the layout-engine port.
//!
//! Everything that names a Blitz type and is not already inside `engine/`
//! belongs here as Phase 5 progresses; the upper layers only see the trait.

use std::time::Instant;

use super::engine_port::LayoutEngine;
use super::{ColorScheme, HtmlDocument, Viewport};

pub(crate) struct BlitzEngine;

impl LayoutEngine for BlitzEngine {
    type Doc = HtmlDocument;

    fn settle(doc: &mut HtmlDocument) {
        let profile = std::env::var_os("CRE_LAYOUT_PROFILE").is_some();
        let started = Instant::now();
        doc.resolve(0.0);
        let first_resolve = started.elapsed().as_secs_f64() * 1000.0;
        for _ in 0..4 {
            doc.handle_messages();
            doc.resolve(0.0);
        }
        if profile {
            eprintln!(
                "  settle: resolve1={first_resolve:.2}ms loop={:.2}ms",
                started.elapsed().as_secs_f64() * 1000.0 - first_resolve
            );
        }
    }
}

pub(crate) fn css_page_geometry(
    width: u32,
    height: u32,
    viewport_scale: f32,
    page_margin: f32,
) -> (u32, f32, f32) {
    let viewport = Viewport::new(width, height, viewport_scale, ColorScheme::Light);
    let (_css_width, css_height) = viewport.logical_size();
    let css_height = css_height.max(1.0);
    let css_margin = page_margin / viewport_scale;
    let css_height_u32 = css_height as u32;
    (css_height_u32, css_height, css_margin)
}

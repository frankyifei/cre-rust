//! Blitz implementation of the layout-engine port.
//!
//! Everything that names a Blitz type and is not already inside `engine/`
//! belongs here as Phase 5 progresses; the upper layers only see the trait.

use std::time::Instant;

use super::HtmlDocument;
use super::engine_port::LayoutEngine;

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

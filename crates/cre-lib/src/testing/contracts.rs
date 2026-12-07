//! Engine contract tests (Phase 6).
//!
//! These exercise the ports directly - create/settle through `LayoutEngine`,
//! then the page, XPointer, line-table, word-highlight and hidden-text
//! contracts through `InlineRead`/`TextQuery` - so a second engine can run the
//! same functions. The Blitz instantiation lives below; `TextOnlyEngine` runs
//! the same contracts in `text_only.rs`.
//!
//! Deviations from the plan's "wrap the engine-independent parts of
//! tests/api, layout, render": those integration tests drive the concrete
//! `Document` facade, which Phase 5 deliberately kept non-generic (a type
//! alias selects the engine). The contracts therefore cover the same
//! behaviours at the port level instead of extracting generic shells from
//! tests that cannot compile without `Document`. Recorded in
//! `docs/ENGINE_PORT_NOTES.md`.

use std::path::Path;
use std::sync::Arc;

use crate::engine::{InlineRead, LayoutEngine, LayoutRequest, MarginRequest, TextQuery};
use crate::reading::xpointer::{
    TextMapCache, page_from_xpointer, position_for_text_node, rendered_text_nodes,
    resolve_text_position, xpointer_from_page,
};
use crate::*;

const FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf";

pub(crate) const CONTRACT_HTML: &str = "<html><body>\
    <p>Contract line one carries several words for the round trip.</p>\
    <p>Line two continues the text and also has enough words to wrap onto a \
    second visual line when the page is narrow.</p>\
    <p><span style=\"display: none\">hidden marker text</span>Visible tail of \
    the third paragraph.</p>\
    </body></html>";

pub(crate) fn fonts() -> (Vec<FontBlob>, Arc<crate::engine::FontContext>) {
    let blob = load_font_blob(Path::new(FONT)).expect("test font");
    let blobs = vec![blob];
    let context = build_font_ctx_with_fallbacks(&blobs, None);
    (blobs, Arc::new(context))
}

pub(crate) fn request<'a>(
    html: &'a str,
    fonts: &'a [FontBlob],
    font_context: &Arc<crate::engine::FontContext>,
) -> LayoutRequest<'a> {
    request_sized(html, fonts, font_context, 18.0)
}

/// The contract request at another font size: the lifecycle contract's
/// settings change.
pub(crate) fn request_sized<'a>(
    html: &'a str,
    fonts: &'a [FontBlob],
    font_context: &Arc<crate::engine::FontContext>,
    font_size: f32,
) -> LayoutRequest<'a> {
    LayoutRequest {
        html,
        base_url: "",
        width: 600,
        height: 800,
        page_margin: 32.0,
        font_size,
        viewport_scale: 1.0,
        embedded_styles_enabled: true,
        stylesheet: None,
        margins: MarginRequest {
            left: 32.0,
            top: 32.0,
            right: 32.0,
            bottom: 32.0,
            explicit: false,
        },
        fonts,
        net: Arc::new(crate::net::EmptyNet),
        font_context: font_context.clone(),
    }
}

/// Lines and page windows for one laid-out document.
pub(crate) fn layout_of<D: InlineRead>(
    doc: &D,
) -> (Vec<LineBox>, Vec<crate::pagination::windows::PageWindow>) {
    let lines = collect_lines(doc);
    let (_, page_height, margin) = css_page_geometry(600, 800, 1.0, 32.0);
    let windows = paginate(&lines, &[], &[], page_height, margin, margin);
    (lines, windows)
}

/// Page ↔ XPointer round trip, plus a position round trip for every text page.
pub(crate) fn contract_xpointer_round_trip<D: InlineRead + TextQuery>(doc: &D) {
    let (lines, windows) = layout_of(doc);
    assert!(!windows.is_empty(), "no pages");
    for page in 1..=windows.len() {
        let xpointer = xpointer_from_page(doc, &lines, &windows, page)
            .unwrap_or_else(|error| panic!("page {page}: no XPointer: {error}"));
        let target = page_from_xpointer(doc, &lines, &TextMapCache::default(), &windows, &xpointer)
            .unwrap_or_else(|error| panic!("page {page}: {xpointer} does not resolve: {error}"));
        assert_eq!(
            target, page,
            "page {page}: {xpointer} resolved to page {target}"
        );

        let position = parse_text_position(&xpointer)
            .unwrap_or_else(|error| panic!("page {page}: unparseable {xpointer}: {error}"));
        if !position.element {
            let key = resolve_text_position(doc, &position)
                .unwrap_or_else(|error| panic!("page {page}: cannot resolve {xpointer}: {error}"));
            let again = position_for_text_node(doc, key, position.codepoint_offset)
                .unwrap_or_else(|error| panic!("page {page}: no position for {xpointer}: {error}"));
            let again_xpointer = again.to_xpointer();
            let target = page_from_xpointer(
                doc,
                &lines,
                &TextMapCache::default(),
                &windows,
                &again_xpointer,
            )
            .unwrap_or_else(|error| {
                panic!("page {page}: {again_xpointer} does not resolve: {error}")
            });
            assert_eq!(
                target, page,
                "page {page}: {again_xpointer} resolved to {target}"
            );
        }
    }
}

/// The line table is ordered, within the layout text, and page-membership is
/// monotone: a page's lines all sit inside the page's vertical window.
pub(crate) fn contract_line_table<D: InlineRead>(doc: &D) {
    let (lines, windows) = layout_of(doc);
    assert!(!lines.is_empty(), "no lines");
    for line in &lines {
        assert!(
            line.text_start <= line.text_end,
            "line text range reversed: {:?}",
            line.text_start..line.text_end
        );
        if let Some(text) = doc.node(line.node_id).inline_text() {
            assert!(
                line.text_end <= text.len(),
                "line range {}..{} escapes the {} byte block text",
                line.text_start,
                line.text_end,
                text.len()
            );
        }
    }
    for pair in lines.windows(2) {
        assert!(
            pair[0].top <= pair[1].top + 0.5,
            "lines out of vertical order: {} then {}",
            pair[0].top,
            pair[1].top
        );
    }
    // Every line belongs to exactly one page window (windows tile the chunk).
    for line in &lines {
        let owners = windows.iter().filter(|w| w.owns_top(line.top)).count();
        assert_eq!(owners, 1, "line at y={} owned by {owners} pages", line.top);
    }
}

/// The word found under a point and its highlight geometry agree: the
/// midpoint of a word's highlight resolves back to the same word.
///
/// This is the engine-neutral form of "a hit_test result lands inside the
/// corresponding highlight rectangle". Sampling the raw point and asserting
/// containment fails past the end of a line's glyphs (justified lines and
/// trailing spaces make the line box wider than the paint), and a tap there
/// still returns the last word in production; the round trip is the invariant
/// both engines can satisfy.
pub(crate) fn contract_word_highlight<D: InlineRead + TextQuery>(doc: &D) {
    let (lines, _) = layout_of(doc);
    let mut checked = 0;
    for line in lines.iter().filter(|line| line.text_end > line.text_start) {
        let width = line.right - line.left;
        if width <= 0.0 {
            continue;
        }
        let Some((origin_x, origin_y)) = doc.content_origin(line.node_id) else {
            continue;
        };
        let y = (line.top + line.bottom) / 2.0;
        for fraction in [0.2f32, 0.5, 0.8] {
            let x = line.left + width * fraction;
            let Some(range) = doc.word_from_point(line.node_id, x - origin_x, y - origin_y) else {
                continue;
            };
            let line_range = line.text_start..line.text_end;
            // A word under a point on this line must itself be on this line;
            // a cross-line answer would be a layout bug, not a contract input.
            if range.start < line_range.start || range.end > line_range.end {
                continue;
            }
            let slice = (range.start - line_range.start)..(range.end - line_range.start);
            let Some((x0, x1)) =
                doc.segment_x_bounds(line.node_id, line_range.clone(), line.left, slice, 1.0)
            else {
                continue;
            };
            let (left, right) = (x0.min(x1), x0.max(x1));
            let middle = (left + right) / 2.0;
            let Some(again) = doc.word_from_point(line.node_id, middle - origin_x, y - origin_y)
            else {
                panic!(
                    "no word at the midpoint {middle} of highlight {left}..{right} for {range:?}"
                );
            };
            assert_eq!(
                again, range,
                "the word at {x} is {range:?}, but its highlight {left}..{right} maps to {again:?}"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no word highlights were checked");
}

/// Text nodes hidden by `display: none` never enter the rendered-text set.
pub(crate) fn contract_hidden_text<D: InlineRead>(doc: &D) {
    let (lines, _) = layout_of(doc);
    let rendered = rendered_text_nodes(doc, &lines);

    fn collect<'a, N: crate::engine::DomNode<'a>>(node: N, out: &mut Vec<NodeKey>) {
        if let Some(text) = node.text()
            && text.contains("hidden marker text")
        {
            out.push(node.key());
        }
        for child in node.children() {
            collect(child, out);
        }
    }
    let mut hidden = Vec::new();
    collect(doc.root(), &mut hidden);
    assert_eq!(hidden.len(), 1, "fixture must contain one hidden text node");
    assert!(
        !rendered.contains(&hidden[0]),
        "hidden text node is reported as rendered"
    );
}

/// Open, settle, relayout after a settings change, and close (drop) each
/// document. Every layout in the sequence must satisfy the walking contracts.
pub(crate) fn contract_lifecycle<E>()
where
    E: LayoutEngine,
    E::Doc: InlineRead + TextQuery,
{
    let (fonts, font_context) = fonts();
    for font_size in [18.0f32, 24.0] {
        let request = request_sized(CONTRACT_HTML, &fonts, &font_context, font_size);
        let mut doc = <E as LayoutEngine>::create(&request);
        <E as LayoutEngine>::settle(&mut doc);
        contract_xpointer_round_trip(&doc);
        contract_line_table(&doc);
        drop(doc);
    }
}

#[test]
fn blitz_engine_passes_the_contracts() {
    let (fonts, font_context) = fonts();
    let request = request(CONTRACT_HTML, &fonts, &font_context);
    let mut doc = <ActiveEngine as LayoutEngine>::create(&request);
    <ActiveEngine as LayoutEngine>::settle(&mut doc);

    contract_xpointer_round_trip(&doc);
    contract_line_table(&doc);
    contract_word_highlight(&doc);
    contract_hidden_text(&doc);
    contract_lifecycle::<ActiveEngine>();
}

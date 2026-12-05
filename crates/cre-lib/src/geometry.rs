//! Line collection, pagination mapping and the dev stage timer.

use blitz_dom::{Node, NodeId};
use blitz_html::HtmlDocument;

use crate::{ContentBox, LineBox, PageWindow, dom::is_replaced_element, ink, pagination, xpointer};

pub(crate) fn collect_lines(root: &Node) -> Vec<LineBox> {
    let mut lines = Vec::new();
    collect_lines_inner(root, &mut lines);
    // A formula's tokens are separate inline layouts whose tops differ by a few
    // pixels, so sorting on their own top interleaves them (a subscript would
    // read before its base). Fold every token onto the formula line that holds
    // it, then keep that line's document order, which is the order the formula
    // is written in: `Z = lim ... exp( ... )`.
    let formula_lines: Vec<(f32, f32)> = lines
        .iter()
        .filter(|line| line.math_root)
        .map(|line| (line.top, line.bottom))
        .collect();
    if !formula_lines.is_empty() {
        for line in lines.iter_mut().filter(|line| line.math && !line.math_root) {
            let center = (line.box_top + line.box_bottom) / 2.0;
            if let Some((top, _)) = formula_lines
                .iter()
                .find(|(top, bottom)| center >= *top - 1.0 && center <= *bottom + 1.0)
            {
                line.sort_top = *top;
            }
        }
    }
    lines.sort_by(|a, b| a.sort_top.total_cmp(&b.sort_top));
    lines
}

/// `class` attribute of an element.
fn element_class(node: &Node) -> Option<&str> {
    node.element_data()?.attrs().iter().find_map(|attr| {
        let local: &str = attr.name.local.as_ref();
        (local == "class").then_some(attr.value.as_str())
    })
}

/// Text nodes that took part in a block's inline layout. Text outside every
/// layout (a `display: none` subtree) is absent, so navigation and XPointer
/// lookups stay on text that is actually rendered.
fn rendered_text_nodes(doc: &HtmlDocument, lines: &[LineBox]) -> std::collections::HashSet<NodeId> {
    let root = doc.root_element();
    let mut seen = std::collections::HashSet::new();
    let mut rendered = std::collections::HashSet::new();
    for line in lines {
        if !seen.insert(line.node_id) {
            continue;
        }
        let block = root.with(line.node_id);
        let Some(layout) = block
            .element_data()
            .and_then(|element| element.inline_layout_data.as_ref())
        else {
            continue;
        };
        if let Some(map) = xpointer::LayoutTextMap::new(block, layout) {
            rendered.extend(map.source_nodes());
        }
    }
    rendered
}

fn collect_lines_inner(node: &Node, out: &mut Vec<LineBox>) {
    if let Some(element) = node.element_data()
        // A replaced element's own line box holds only the object replacement
        // character; its rect is paginated as a content box instead.
        && !is_replaced_element(element.name.local.as_ref())
        && let Some(inline_layout) = element.inline_layout_data.as_ref()
    {
        let root_layout = node.unrounded_layout();
        let inset = root_layout.padding + root_layout.border;
        let origin_y = inset.top + inline_layout.block_offset;
        let has_top_decoration = root_layout.border.top + root_layout.padding.top > 0.0;
        let root_top = node.absolute_position(0.0, 0.0).y;
        for (line_index, line) in inline_layout.layout.lines().enumerate() {
            let metrics = line.metrics();
            let line_x = metrics.offset + metrics.inline_min_coord;
            let top = node
                .absolute_position(inset.left, origin_y + metrics.block_min_coord)
                .y;
            let bottom = node
                .absolute_position(inset.left, origin_y + metrics.block_max_coord)
                .y;
            // Parley's line box is quantized from the font's declared
            // metrics, while the painter draws at the glyphs' real positions.
            // The selection box uses one reference per font (`ink`), so it
            // does not move with the glyphs a line happens to contain. The
            // per-line glyph extent is still measured for the paint window: a
            // text page starts at its first line's actual ink so the page
            // above is not clipped through a descender.
            let mut ink_top = f32::INFINITY;
            let mut select_top = f32::INFINITY;
            let mut select_bottom = f32::NEG_INFINITY;
            for item in line.items() {
                let parley::layout::PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                let run_style = run.run();
                let font = run_style.font();
                let Some(font_ink) = ink::font_ink(font) else {
                    continue;
                };
                let scale = run_style.font_size() / font_ink.units_per_em;
                // The box is as tall as the line box and starts at the font's
                // ink reference: adjacent boxes of one font meet exactly.
                let baseline = node
                    .absolute_position(inset.left, origin_y + run.baseline())
                    .y;
                let run_top = baseline - font_ink.top * scale;
                select_top = select_top.min(run_top);
                select_bottom = select_bottom.max(run_top + (bottom - top));
                for glyph in run.positioned_glyphs() {
                    let Some((_, y_max)) = ink::glyph_bounds(font, glyph.id as u16) else {
                        continue;
                    };
                    // parley_engine stores glyph.y relative to the baseline
                    // (its positioned_glyphs adds run.baseline), while
                    // cre-paint places the outline there too. The outline's
                    // y-down displacement is -font-space y, so a CFF/TrueType
                    // bound above the baseline becomes a negative y-offset.
                    let baseline = node.absolute_position(inset.left, origin_y + glyph.y).y;
                    ink_top = ink_top.min(baseline - f32::from(y_max) * scale);
                }
            }
            if !ink_top.is_finite() {
                ink_top = top;
            }
            if !select_top.is_finite() {
                select_top = top;
                select_bottom = bottom;
            }
            let left = node
                .absolute_position(inset.left + line_x, origin_y + metrics.block_min_coord)
                .x;
            let right = node
                .absolute_position(
                    inset.left + metrics.offset + metrics.inline_max_coord,
                    origin_y + metrics.block_min_coord,
                )
                .x;
            let source_element_id = line.runs().find_map(|run| {
                run.clusters()
                    .next()
                    .map(|cluster| cluster.style().brush.id)
            });
            let visual_top = if line_index == 0 && has_top_decoration {
                top.min(root_top)
            } else {
                top
            };
            let text_range = line.text_range();
            // An inline replaced element (an `<img>`, an inline `<svg>`) is a
            // line of its own that holds only the object replacement character
            // U+FFFC. Blitz reports its rect through `collect_content_boxes`,
            // which is what paginates it; keeping the placeholder line as well
            // produced two page starts for one tall picture (a blank page
            // followed by the picture). crengine has no text for it either.
            //
            // The line's node is the anonymous block that wraps the picture, so
            // neither its tag nor its box says "image": the text is the only
            // signal. TODO(upstream): drop this check once Blitz exposes a
            // replaced line (or stops laying the placeholder out as text).
            let placeholder = inline_layout
                .text
                .get(text_range.clone())
                .is_some_and(|text| {
                    text.contains('\u{FFFC}')
                        && text
                            .chars()
                            .all(|ch| ch == '\u{FFFC}' || ch.is_whitespace())
                });
            if placeholder {
                continue;
            }
            let class = element_class(node);
            let math = class
                .map(|value| {
                    value
                        .split_whitespace()
                        .any(|name| name.starts_with("cre-m"))
                })
                .unwrap_or(false);
            let math_root = class
                .map(|value| value.split_whitespace().any(|name| name == "cre-math"))
                .unwrap_or(false);
            // A math token's own inline layout is as tall as the formula; the
            // glyph box is what a selection should cover.
            let own_top = node.absolute_position(0.0, 0.0).y;
            let own_bottom = own_top + root_layout.size.height;
            let (box_top, box_bottom) = if math && own_bottom > own_top && own_bottom < bottom {
                (own_top.max(top), own_bottom.max(top))
            } else {
                (top, bottom)
            };
            out.push(LineBox {
                node_id: node.id,
                text_start: text_range.start,
                text_end: text_range.end,
                source_element_id,
                left,
                right,
                top,
                visual_top,
                bottom,
                ink_top,
                select_top,
                select_bottom,
                box_top,
                box_bottom,
                math,
                math_root,
                sort_top: top,
            });
        }
    }
    if let Some(layout_children) = node.layout_children.borrow().as_ref() {
        for child in layout_children.iter() {
            collect_lines_inner(node.with(*child), out);
        }
    }
}

pub(crate) struct StageTimer {
    enabled: bool,
    stages: Vec<(&'static str, f64)>,
    last: std::time::Instant,
}

impl StageTimer {
    pub(crate) fn new() -> Self {
        Self {
            enabled: std::env::var_os("CRE_LAYOUT_PROFILE").is_some(),
            stages: Vec::new(),
            last: std::time::Instant::now(),
        }
    }

    /// Start the timing window from now, independent of construction time.
    pub(crate) fn reset(&mut self) {
        self.last = std::time::Instant::now();
    }

    pub(crate) fn mark(&mut self, stage: &'static str) {
        if !self.enabled {
            return;
        }
        let now = std::time::Instant::now();
        self.stages
            .push((stage, now.duration_since(self.last).as_secs_f64() * 1000.0));
        self.last = now;
    }

    pub(crate) fn report(&self, chunk: usize) {
        if !self.enabled {
            return;
        }
        let mut line = format!("profile chunk {chunk}:");
        for (stage, ms) in &self.stages {
            line.push_str(&format!(" {stage}={ms:.1}"));
        }
        eprintln!("{line}");
    }
}

/// reference grown to the metric line height (computed once in `collect_lines`).
/// Shared by pagination and `snapshot_page_boxes` so the break decision uses
/// exactly the box the reader sees.
fn selection_box_span(line: &LineBox) -> (f32, f32) {
    (line.select_top, line.select_bottom)
}

/// Paginates a chunk: maps the line boxes and image boxes into the pure
/// spans `pagination` works on.
pub(crate) fn paginate(
    lines: &[LineBox],
    boxes: &[ContentBox],
    forced_breaks: &[f32],
    page_height: f32,
    margin_top: f32,
    margin_bottom: f32,
) -> Vec<PageWindow> {
    let spans: Vec<pagination::LineSpan> = lines
        .iter()
        .map(|line| pagination::LineSpan {
            top: line.top,
            visual_top: line.visual_top,
            bottom: line.bottom,
            // Same full-height box snapshot_page_boxes uses for selections:
            // painted ink grown to the metric line height. This keeps page
            // breaks consistent with the boxes the reader sees.
            full_box_bottom: selection_box_span(line).1,
            ink_top: line.ink_top,
            has_text: line.text_end > line.text_start,
        })
        .collect();
    let blocks: Vec<pagination::BlockSpan> = boxes
        .iter()
        .map(|box_| pagination::BlockSpan {
            top: box_.top,
            bottom: box_.bottom,
        })
        .collect();
    pagination::paginate(
        &spans,
        &blocks,
        forced_breaks,
        pagination::PageGeometry {
            page_height,
            margin_top,
            margin_bottom,
        },
    )
}

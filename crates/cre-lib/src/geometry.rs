//! Line collection, pagination mapping and the dev stage timer.

use crate::engine::{AttrName, DomNode, InlineLine, InlineRead};

use crate::{ContentBox, LineBox, pagination::windows::PageWindow};

pub(crate) fn collect_lines<D: InlineRead>(doc: &D) -> Vec<LineBox> {
    let mut lines = Vec::new();
    doc.for_each_inline_line(&mut |line: InlineLine| {
        if line.placeholder {
            return;
        }
        let node = doc.node(line.block);
        let class = node.attr(AttrName::Class);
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
        let (box_top, box_bottom) =
            if math && line.own_bottom > line.own_top && line.own_bottom < line.bottom {
                (line.own_top.max(line.top), line.own_bottom.max(line.top))
            } else {
                (line.top, line.bottom)
            };
        lines.push(LineBox {
            node_id: line.block,
            text_start: line.text.start,
            text_end: line.text.end,
            source_element_id: line.source_element,
            left: line.left,
            right: line.right,
            top: line.top,
            visual_top: line.visual_top,
            bottom: line.bottom,
            ink_top: line.ink_top,
            select_top: line.select_top,
            select_bottom: line.select_bottom,
            box_top,
            box_bottom,
            math,
            math_root,
            sort_top: line.top,
        });
    });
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
    let spans: Vec<crate::pagination::windows::LineSpan> = lines
        .iter()
        .map(|line| crate::pagination::windows::LineSpan {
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
    let blocks: Vec<crate::pagination::windows::BlockSpan> = boxes
        .iter()
        .map(|box_| crate::pagination::windows::BlockSpan {
            top: box_.top,
            bottom: box_.bottom,
        })
        .collect();
    crate::pagination::windows::paginate(
        &spans,
        &blocks,
        forced_breaks,
        crate::pagination::windows::PageGeometry {
            page_height,
            margin_top,
            margin_bottom,
        },
    )
}

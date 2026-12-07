//! Rough measurements and text helpers shared by the MathML layout handlers.
//!
//! These are deliberately coarse `em` estimates: fences and diagonal strikes
//! only need a close enough size, and the line-box figures are part of the
//! pagination contract.

use roxmltree::Node;

pub(super) fn element_children<'a, 'input>(
    node: Node<'a, 'input>,
) -> impl Iterator<Item = Node<'a, 'input>> {
    node.children().filter(|child| child.is_element())
}

/// Rough content height in `em`, used to stretch fences and radicals. It only
/// needs to be close enough: Chrome/crengine use real font metrics, but the
/// heights here differ by a fraction of an em.
pub(super) fn estimate_height(node: Node<'_, '_>, display: bool) -> f32 {
    estimate_extent(node, display, false)
}

/// Height a stretched fence has to cover.
///
/// Same model as [`estimate_height`] — which is what the generated line boxes
/// reserve — but a fence must also cover what sticks out of a row: a
/// superscript rises `0.55 + 0.7*script` above the baseline plus the font's
/// descent below it, and a subscript hangs 0.25em below the baseline. Sizing
/// the fence with the line-box figure left `(x²)` and the top row of a
/// piecewise table uncovered.
pub(super) fn estimate_ink_height(node: Node<'_, '_>, display: bool) -> f32 {
    estimate_extent(node, display, true)
}

fn estimate_extent(node: Node<'_, '_>, display: bool, ink: bool) -> f32 {
    if node.is_text() {
        return 1.0;
    }
    if !node.is_element() {
        return 1.0;
    }
    let name = node.tag_name().name().to_ascii_lowercase();
    let children: Vec<Node> = element_children(node).collect();
    // `emit_operator` enlarges a large operator, so it is taller than a token.
    if name == "mo" && is_large_operator(&token_text(node)) {
        return if display { 1.5 } else { 1.2 };
    }
    let max_child = |children: &[Node]| {
        children
            .iter()
            .map(|child| estimate_extent(*child, display, ink))
            .fold(1.0_f32, f32::max)
    };
    match name.as_str() {
        "math" | "mrow" | "mstyle" | "merror" | "mphantom" | "menclose" | "semantics" => {
            max_child(&children)
        }
        "mfrac" => {
            let numerator = children
                .first()
                .map(|c| estimate_extent(*c, display, ink))
                .unwrap_or(1.0);
            let denominator = children
                .get(1)
                .map(|c| estimate_extent(*c, display, ink))
                .unwrap_or(1.0);
            // A stacked fraction adds the rule and the gaps around it, but its
            // two lines overlap for the part that straddles the baseline, so
            // adding both heights overestimates tall nests badly.
            (numerator.max(denominator) + 0.9).max(1.7)
        }
        "msup" => {
            let base = children
                .first()
                .map(|c| estimate_extent(*c, display, ink))
                .unwrap_or(1.0);
            let script = children
                .get(1)
                .map(|c| estimate_extent(*c, display, ink))
                .unwrap_or(1.0);
            // The script is drawn at 0.7em and raised 0.55em, so it reaches
            // `0.55 + 0.7*script` above the baseline; a fence also keeps the
            // font's 0.25em descent below the base.
            let overhang = if ink { 0.8 } else { 0.55 };
            base.max(script * 0.7 + overhang)
        }
        "msub" => {
            let base = children
                .first()
                .map(|c| estimate_extent(*c, display, ink))
                .unwrap_or(1.0);
            let script = children
                .get(1)
                .map(|c| estimate_extent(*c, display, ink))
                .unwrap_or(1.0);
            // A subscript hangs 0.25em below the baseline, inside the base's
            // own descent, so it rarely makes the row taller; the line-box
            // figure keeps the old (larger) value so pagination stays put.
            let overhang = if ink { 0.25 } else { 0.55 };
            base.max(script * 0.7 + overhang)
        }
        "msubsup" => {
            let base_node = children.first();
            let base = base_node
                .map(|c| estimate_extent(*c, display, ink))
                .unwrap_or(1.0);
            // Display style stacks the limits of a large operator above and
            // below it (see `render_scripts`); otherwise the scripts sit at the
            // side and only stick out a little.
            let stacked = display
                && base_node.is_some_and(|node| {
                    is_large_operator_node(*node) && !is_integral(&token_text(*node))
                });
            if stacked { base + 1.1 } else { base.max(1.2) }
        }
        "munderover" => {
            // `render_limits` always stacks the two scripts.
            let base = children
                .first()
                .map(|c| estimate_extent(*c, display, ink))
                .unwrap_or(1.0);
            base + 1.1
        }
        "munder" | "mover" => {
            let base = children
                .first()
                .map(|c| estimate_extent(*c, display, ink))
                .unwrap_or(1.0);
            base + 0.55
        }
        "msqrt" | "mroot" => max_child(&children) + 0.05,
        "mfenced" => max_child(&children),
        "mtable" => {
            // A row is its content's line box plus the cell padding
            // (`.cre-mtable td` uses 0.12em top and bottom); summing only the
            // content heights left fences around matrices short.
            let mut total: f32 = 0.0;
            for row in &children {
                let cells: Vec<Node> = element_children(*row).collect();
                total += max_child(&cells) + 0.3;
            }
            total.max(1.0)
        }
        "mtr" | "mtd" | "mth" => max_child(&children),
        _ => max_child(&children),
    }
}

/// Rough content width in `em`. Only used to angle `menclose` diagonal strikes
/// corner to corner, so a coarse token-width model is enough.
/// The width an `mspace` asks for, in em (default 0.25em per MathML core).
pub(super) fn estimate_mspace_width(node: Node<'_, '_>) -> f32 {
    node.attribute("width")
        .and_then(parse_length_em)
        .unwrap_or(0.25)
        .clamp(0.0, 40.0)
}

/// `1.5em` / `2em` / `12px` / `0.3` (unitless is em) to em.
pub(super) fn parse_length_em(value: &str) -> Option<f32> {
    let value = value.trim();
    let (number, unit) = value.split_at(
        value
            .find(|ch: char| !(ch.is_ascii_digit() || ch == '.' || ch == '-' || ch == '+'))
            .unwrap_or(value.len()),
    );
    let number: f32 = number.parse().ok()?;
    if !number.is_finite() || number < 0.0 {
        return None;
    }
    Some(match unit.trim() {
        "em" | "" => number,
        "ex" => number * 0.5,
        "px" => number / 16.0,
        "pt" => number / 12.0,
        "cm" => number / 0.42,
        "mm" => number / 4.2,
        "in" => number * 6.0,
        _ => number,
    })
}

pub(super) fn estimate_width(node: Node<'_, '_>) -> f32 {
    if node.is_text() {
        return 0.5;
    }
    if !node.is_element() {
        return 0.5;
    }
    let name = node.tag_name().name().to_ascii_lowercase();
    let children: Vec<Node> = element_children(node).collect();
    let sum = |children: &[Node]| -> f32 {
        children
            .iter()
            .map(|child| estimate_width(*child))
            .sum::<f32>()
    };
    let max = |children: &[Node]| -> f32 {
        children
            .iter()
            .map(|child| estimate_width(*child))
            .fold(0.0_f32, f32::max)
    };
    match name.as_str() {
        "math" | "mrow" | "mstyle" | "merror" | "mphantom" | "semantics" | "mtr" | "mtd"
        | "mth" => sum(&children),
        "mspace" => estimate_mspace_width(node),
        "menclose" => sum(&children) + 0.24,
        "mfrac" => max(&children) + 0.3,
        "msup" | "msub" => {
            let base = children.first().map(|c| estimate_width(*c)).unwrap_or(0.5);
            let script = children.get(1).map(|c| estimate_width(*c)).unwrap_or(0.5);
            base + script * 0.6
        }
        "msubsup" | "munderover" | "mmultiscripts" => {
            let base = children.first().map(|c| estimate_width(*c)).unwrap_or(0.5);
            base + children
                .iter()
                .skip(1)
                .map(|c| estimate_width(*c))
                .fold(0.0_f32, f32::max)
                * 0.7
        }
        "munder" | "mover" => {
            let base = children.first().map(|c| estimate_width(*c)).unwrap_or(0.5);
            let script = children.get(1).map(|c| estimate_width(*c)).unwrap_or(0.5);
            base.max(script)
        }
        "msqrt" => sum(&children) + 0.86,
        "mroot" => sum(&children) + 1.12,
        "mfenced" => sum(&children) + 0.6,
        "mtable" => {
            // Column widths are not tracked; approximate a row's width by the
            // widest row's summed cells.
            let mut widest = 0.0_f32;
            for row in &children {
                let cells: Vec<Node> = element_children(*row).collect();
                widest = widest.max(
                    cells
                        .iter()
                        .map(|cell| estimate_width(*cell) + 0.5)
                        .sum::<f32>(),
                );
            }
            widest
        }
        _ => {
            let text = token_text(node);
            let chars = text.chars().count();
            if chars == 0 {
                sum(&children).max(0.5)
            } else {
                // Digits and letters are around half an em wide; punctuation
                // and operators a little less.
                let wide = text
                    .chars()
                    .filter(|c| c.is_alphanumeric() || *c > '\u{2000}')
                    .count();
                let narrow = chars - wide;
                (wide as f32 * 0.55 + narrow as f32 * 0.4).max(0.45)
            }
        }
    }
}

pub(super) fn token_text(node: Node<'_, '_>) -> String {
    let mut out = String::new();
    for child in node.children() {
        if child.is_text() {
            out.push_str(child.text().unwrap_or_default());
        }
    }
    out
}

pub(super) fn is_large_operator_node(node: Node<'_, '_>) -> bool {
    node.is_element() && node.tag_name().name().eq_ignore_ascii_case("mo") && {
        let text = token_text(node);
        is_large_operator(&text)
    }
}

pub(super) fn is_large_operator(text: &str) -> bool {
    matches!(
        text,
        "∫" | "∬"
            | "∭"
            | "∮"
            | "∯"
            | "∰"
            | "∑"
            | "∏"
            | "∐"
            | "⋃"
            | "⋂"
            | "⋁"
            | "⋀"
            | "⨁"
            | "⨂"
            | "⨀"
            | "⨄"
            | "⨆"
    )
}

pub(super) fn is_integral(text: &str) -> bool {
    matches!(text, "∫" | "∬" | "∭" | "∮" | "∯" | "∰")
}

pub(super) fn is_fence(text: &str) -> bool {
    matches!(
        text,
        "(" | ")"
            | "["
            | "]"
            | "{"
            | "}"
            | "|"
            | "‖"
            | "⟨"
            | "⟩"
            | "⌈"
            | "⌉"
            | "⌊"
            | "⌋"
            | "⟦"
            | "⟧"
    )
}

pub(super) fn operator_class(text: &str) -> &'static str {
    if text == "\u{2062}" || text == "\u{2063}" || text.trim().is_empty() {
        return "cre-mo-invisible";
    }
    if matches!(
        text,
        "+" | "−"
            | "-"
            | "±"
            | "∓"
            | "×"
            | "⋅"
            | "·"
            | "*"
            | "∗"
            | "/"
            | "÷"
            | "∪"
            | "∩"
            | "∧"
            | "∨"
            | "⊕"
            | "⊗"
            | "⊙"
    ) {
        return "cre-mo-bin";
    }
    if matches!(
        text,
        "=" | "≠"
            | "≈"
            | "≡"
            | "<"
            | ">"
            | "≤"
            | "≥"
            | "→"
            | "←"
            | "↔"
            | "⇒"
            | "⇐"
            | "⇔"
            | "∈"
            | "∉"
            | "⊂"
            | "⊃"
            | "⊆"
            | "⊇"
            | "∼"
            | "≃"
            | "≅"
            | "∝"
    ) {
        return "cre-mo-rel";
    }
    if matches!(text, "," | ";" | ":") {
        return "cre-mo-punct";
    }
    "cre-mo-op"
}

pub(super) fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(super) fn escape_attr(value: &str) -> String {
    escape_html(value)
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

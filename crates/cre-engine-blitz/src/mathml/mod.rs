//! Small MathML presentation-subset translator for the Blitz-based engine.
//!
//! Blitz has no MathML layout. The approach here follows crengine's
//! `MathMLHelper`: transform the MathML tree into ordinary HTML boxes that the
//! existing HTML layout understands (inline blocks, `sup`/`sub`, tables and
//! borders), instead of implementing a separate math layout engine. We learned
//! the approach from crengine, which does the rewrite inside its DOM builder
//! and stretches operators while laying out a line; here the rewrite runs
//! before Blitz parses the chunk and the engine reports the measured content
//! height back.
//!
//! This is deliberately a presentation subset: tokens, `mrow`, `mfenced`,
//! `msup`/`msub`/`msubsup`, `munder`/`mover`/`munderover`, `mfrac`,
//! `msqrt`/`mroot`, `mtable`, `mspace`, `mpadded`, `mstyle`, `merror`,
//! `mphantom`, `menclose`, `mmultiscripts` and `maction`.
//!
//! Scripts are positioned with CSS baseline shifts computed from the font's
//! OpenType MATH constants, fences are measured against the content they cover
//! and stretched with CSS transforms (the tiny-skia painter applies those as
//! glyph transforms), and radical signs are drawn from strokes plus a separate
//! vinculum element, so they do not depend on the font's `√` glyph. Large
//! operators use display-style limits. [`MathMetrics`] reads the MATH table of
//! the selected math font and falls back to the crengine/Chrome defaults when
//! there is none.
//!
//! Presentation attributes (`mathcolor`, `mathbackground`, `mathsize`,
//! `mathvariant`) and the author's `class`/`style` are carried onto the
//! generated HTML, so a book's MathML CSS applies to the rewritten boxes.
//! `mtable` keeps its frame, row/column rules and row/column alignment; the
//! rules are 1px background gradients because Blitz does not paint a border
//! on only one side of a shared cell edge.
//!
//! Remaining limits: absolute `mpadded` sizes (only increments are honoured),
//! a full MathML operator dictionary, multi-glyph stretchy composition and the
//! finest mtable/multiscript placement are not implemented; operator spacing
//! uses CSS margins by operator class.

mod font;
mod measure;
mod metrics;
mod render;

pub use font::MathFont;
pub use metrics::{FENCE_CHARS, MathMetrics};

use render::rewrite_fragment;

/// CSS needed by the generated HTML. The engine appends this once per chunk.
pub const CSS: &str = r#"
.cre-math { font-family: serif; line-height: 1.15; white-space: nowrap; }
.cre-math[data-display="block"] { display: block; text-align: center; margin: 0.6em 0; }
/* Blitz computes the advance of italic runs from the upright face, which
   makes the following glyph overlap. Skewing an inline-block token paints the
   same oblique shape without touching the measured advance. */
.cre-mi { display: inline-block; transform: skewX(-10deg); transform-origin: center; }
.cre-mi-upright { display: inline-block; }
.cre-mn, .cre-mo, .cre-mtext { font-style: normal; }
.cre-mrow, .cre-mstyle, .cre-merror, .cre-mphantom, .cre-menclose { display: inline; }
.cre-mo { display: inline-block; margin: 0 0.05em; }
.cre-mo-bin { margin: 0 0.22em; }
.cre-mo-unary { margin: 0 0.05em; }
.cre-mo-rel { margin: 0 0.28em; }
.cre-mo-invisible { margin: 0; }
.cre-mo-large { font-size: 1.35em; line-height: 1; vertical-align: middle; margin: 0 0.08em; }
.cre-fence { margin: 0; display: inline-block; line-height: 1; vertical-align: middle; transform-origin: center; }
/* A delimited group is one inline-block: the line breaker moves `( ... )` to
   the next line as a unit instead of leaving the opening fence at the end of
   the previous line with its content below. */
.cre-fence-group { display: inline-block; vertical-align: baseline; white-space: nowrap; }
.cre-script { white-space: nowrap; }
.cre-sup, .cre-sub { display: inline-block; font-size: 0.7em; line-height: 1; }
.cre-sup { vertical-align: 0.55em; }
.cre-sub { vertical-align: -0.25em; }
.cre-script-stack { display: inline-block; vertical-align: middle; font-size: 0.7em; line-height: 0.95; }
.cre-script-stack > span { display: block; }
.cre-limits { display: inline-block; text-align: center; vertical-align: middle; }
.cre-limits-base { display: block; line-height: 1.1; }
.cre-limits-over, .cre-limits-under { display: block; font-size: 0.7em; line-height: 1; }
.cre-limits-under { padding-top: 0.08em; }
.cre-mo-hstretch { display: block; text-align: center; }
.cre-limits-over { padding-bottom: 0.04em; }
.cre-mfrac { display: inline-block; vertical-align: middle; text-align: center; margin: 0 0.15em; }
.cre-mfrac-num { display: block; padding: 0 0.15em 0.06em 0.15em; border-bottom: 1px solid currentColor; line-height: 1.1; }
.cre-mfrac-den { display: block; padding: 0.12em 0.15em 0 0.15em; line-height: 1.1; }
/* A radical is drawn, not scaled: the vinculum is the wrapper's top border and
   the surd is two thin strokes, so the sign keeps its stroke weight at any
   height and always meets the bar. A stretched `√` glyph cannot do either
   (scaling thickens its strokes and its ink does not line up with the bar). */
.cre-msqrt { display: inline-block; position: relative; vertical-align: middle; white-space: nowrap; padding: 0.12em 0 0 0; }
/* The overbar starts where the drawn surd's tip ends, not at the wrapper's
   left edge (which is the radical's own width). */
.cre-vinculum { position: absolute; top: 0; height: 0; border-top: 1px solid currentColor; }
.cre-surd { position: absolute; left: 0; top: 0; width: 0.62em; }
.cre-surd-stroke { position: absolute; background: currentColor; }
.cre-msqrt-body { display: inline-block; }
.cre-mroot { display: inline-block; }
.cre-mroot-index { position: absolute; left: 0.02em; top: 0.08em; width: 0.34em; font-size: 0.55em; line-height: 1; text-align: right; }
.cre-mtable-wrap { display: inline-block; vertical-align: middle; }
/* Book stylesheets commonly style every table (`width: 90%`, cell borders,
   sans-serif 80% cells). Math tables are layout scaffolds: reset those. */
.cre-mtable { border-collapse: collapse !important; border-spacing: 0 !important; margin: 0 !important; border: none !important; width: auto !important; }
.cre-mtable tbody { background: transparent !important; }
.cre-mtable td { border: none !important; background: transparent !important; padding: 0.12em 0.5em !important; text-align: center; vertical-align: middle; line-height: 1.15 !important; font-family: inherit !important; font-size: 1em !important; }
.cre-mphantom { visibility: hidden; }
.cre-mpadded { display: inline-block; }
.cre-menclose { display: inline-block; line-height: 1.2; }
.cre-strike-h, .cre-strike-v, .cre-strike-diag { position: absolute; background: currentColor; }
.cre-strike-h { left: 0; right: 0; height: 1px; top: 50%; }
.cre-strike-v { top: 0; bottom: 0; width: 1px; left: 50%; }
.cre-strike-diag { left: 50%; top: 50%; height: 1px; transform-origin: center; }
.cre-mmultiscripts { white-space: nowrap; }
.cre-ms-pre { margin-right: 0.05em; }
.cre-merror { color: #b00000; }
.cre-mspace { display: inline-block; }
"#;

/// The math stylesheet. `font` supplies the math family and, through it, the
/// script shifts and rule thickness; pass `None` to keep the built-in defaults.
pub fn css(font: Option<&MathFont>) -> String {
    let metrics = font.map(|font| font.metrics).unwrap_or_default();
    let mut out = String::from(CSS);
    if let Some(font) = font {
        out.push_str(&format!(
            "\n.cre-math {{ font-family: \"{}\", serif !important; }}\n",
            css_string(&font.family)
        ));
    }
    out.push_str(&format!(
        "\n.cre-sup {{ vertical-align: {:.3}em; }}\n\
         .cre-sub {{ vertical-align: -{:.3}em; }}\n\
         .cre-sup, .cre-sub, .cre-script-stack {{ font-size: {:.3}em; }}\n\
         .cre-mfrac-num {{ border-bottom-width: {:.3}em; }}\n\
         .cre-vinculum {{ border-top-width: {:.3}em; }}\n",
        metrics.sup_shift_up,
        metrics.sub_shift_down,
        metrics.script_scale,
        metrics.fraction_rule,
        metrics.radical_rule,
    ));
    out
}

fn css_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Rewrite every `<math>...</math>` subtree in an HTML document into ordinary
/// HTML elements. If a fragment cannot be parsed as XML it is left untouched.
#[cfg(test)]
pub fn rewrite_mathml(html: &str) -> String {
    rewrite_mathml_with(html, None)
}

/// Like [`rewrite_mathml`], but uses the math font's metrics for script
/// placement and fence sizing.
pub fn rewrite_mathml_with(html: &str, font: Option<&MathFont>) -> String {
    let metrics = font.map(|font| font.metrics).unwrap_or_default();
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while let Some(relative) = lower[cursor..].find("<math") {
        let start = cursor + relative;
        let Some(end) = find_math_end(&lower, start) else {
            break;
        };
        out.push_str(&html[cursor..start]);
        let fragment = &html[start..end];
        match rewrite_fragment(fragment, metrics) {
            Some(rewritten) => out.push_str(&rewritten),
            None => out.push_str(fragment),
        }
        cursor = end;
    }
    out.push_str(&html[cursor..]);
    out
}

fn find_math_end(lower: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut cursor = start;
    while cursor < lower.len() {
        let open = lower[cursor..].find("<math");
        let close = lower[cursor..].find("</math");
        match (open, close) {
            (None, None) => return None,
            (None, Some(close)) => {
                let close_start = cursor + close;
                if depth <= 1 {
                    return lower[close_start..]
                        .find('>')
                        .map(|offset| close_start + offset + 1);
                }
                depth -= 1;
                cursor = close_start + 6;
            }
            (Some(open), Some(close)) if open < close => {
                depth += 1;
                cursor += open + 5;
            }
            (_, Some(close)) => {
                let close_start = cursor + close;
                if depth <= 1 {
                    return lower[close_start..]
                        .find('>')
                        .map(|offset| close_start + offset + 1);
                }
                depth -= 1;
                cursor = close_start + 6;
            }
            (Some(open), None) => {
                depth += 1;
                cursor += open + 5;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests;

/// Declarations for a fence whose covered height the layout pass measured.
pub fn fence_style_for_measured(
    text: &str,
    box_height: f32,
    target: f32,
    align: f32,
    metrics: MathMetrics,
) -> String {
    render::fence_style_for_measured(text, box_height, target, align, metrics)
}

use crate::render::{fence_scale, stretched_fence_style};
use crate::{CSS, FENCE_CHARS, MathFont, MathMetrics, css, rewrite_mathml};
#[test]
fn horizontal_operators_stretch_to_their_base() {
    let html = r#"<math><mover><mrow><mi>a</mi><mo>+</mo><mi>b</mi></mrow><mo>&#x23DE;</mo></mover></math>"#;
    let out = rewrite_mathml(html);
    assert!(
        out.contains("cre-mo-hstretch"),
        "overbrace should be stretched: {out}"
    );
    assert!(
        out.contains("scaleX("),
        "expected a horizontal scale: {out}"
    );

    // A non-stretchy script is left alone.
    let plain = r#"<math><mover><mi>a</mi><mi>b</mi></mover></math>"#;
    let out = rewrite_mathml(plain);
    assert!(!out.contains("cre-mo-hstretch"), "plain mover: {out}");
}

#[test]
fn rewrites_superscript_and_fenced_expression() {
    let html = r#"<p>x<math xmlns="http://www.w3.org/1998/Math/MathML"><mrow><mi>x</mi><mo>=</mo><msup><mfenced><mrow><mi>a</mi><mo>+</mo><mi>b</mi></mrow></mfenced><mn>2</mn></msup></mrow></math></p>"#;
    let out = rewrite_mathml(html);
    assert!(out.contains("cre-sup"), "{out}");
    assert!(out.contains("cre-mn\">2"), "{out}");
    assert!(out.contains("cre-fence"), "{out}");
    assert!(out.contains("<span class=\"cre-mi\">x</span>"), "{out}");
    assert!(!out.contains("<math"), "{out}");
}

#[test]
fn rewrites_fraction_and_root() {
    let html = r#"<math xmlns="http://www.w3.org/1998/Math/MathML"><mfrac><mn>1</mn><mn>2</mn></mfrac><msqrt><mi>x</mi></msqrt></math>"#;
    let out = rewrite_mathml(html);
    assert!(out.contains("cre-mfrac-num"), "{out}");
    assert!(out.contains("cre-mfrac-den"), "{out}");
    assert!(out.contains("cre-msqrt"), "{out}");
}

#[test]
fn scripts_stack_under_and_over() {
    let html = r#"<math display="block"><msubsup><mi>x</mi><mi>i</mi><mn>2</mn></msubsup><munder><mo>lim</mo><mi>x</mi></munder></math>"#;
    let out = rewrite_mathml(html);
    assert!(out.contains("cre-script-stack"), "{out}");
    assert!(out.contains("cre-limits-under"), "{out}");
}

#[test]
fn large_operator_scripts_hang_off_the_operator_ends() {
    // A lone script on `∫` is shifted off the middle of the sign: down for
    // a subscript, up for a superscript.
    let sub =
        rewrite_mathml(r#"<math><msub><mo>∫</mo><msup><mi>ℝ</mi><mi>N</mi></msup></msub></math>"#);
    assert!(sub.contains("cre-script-stack"), "{sub}");
    assert!(sub.contains("vertical-align:-"), "{sub}");
    let sup = rewrite_mathml(r#"<math><msup><mo>∫</mo><mi>b</mi></msup></math>"#);
    assert!(sup.contains("vertical-align:"), "{sup}");
    assert!(!sup.contains("vertical-align:-"), "{sup}");

    // A pair is spread apart so the superscript reaches the top of the
    // operator and the subscript its foot.
    let both = rewrite_mathml(r#"<math><msubsup><mo>∫</mo><mi>a</mi><mi>b</mi></msubsup></math>"#);
    assert!(both.contains("line-height:"), "{both}");
    assert!(both.contains("cre-script-stack"), "{both}");
}

#[test]
fn ordinary_scripts_keep_glyph_relative_offsets() {
    let sub = rewrite_mathml(r#"<math><msub><mi>x</mi><mi>i</mi></msub></math>"#);
    assert!(sub.contains("cre-sub"), "{sub}");
    assert!(!sub.contains("cre-op-scripts"), "{sub}");
    let pair = rewrite_mathml(r#"<math><msubsup><mi>x</mi><mi>i</mi><mn>2</mn></msubsup></math>"#);
    assert!(pair.contains("cre-script-stack"), "{pair}");
    assert!(!pair.contains("cre-op-scripts"), "{pair}");
}

#[test]
fn munderover_keeps_the_mathml_script_order() {
    // MathML orders the scripts as base, underscript, overscript.
    let out = rewrite_mathml(
        r#"<math display="block"><munderover><mo>∑</mo><mrow><mi>k</mi><mo>=</mo><mn>1</mn></mrow><mi>∞</mi></munderover></math>"#,
    );
    let over = out
        .split("cre-limits-over")
        .nth(1)
        .expect("over limit")
        .split("cre-limits-base")
        .next()
        .expect("base");
    let under = out.split("cre-limits-under").nth(1).expect("under limit");
    assert!(
        over.contains("cre-mi\">∞<"),
        "the overscript must be above: {out}"
    );
    assert!(
        under.contains("cre-mi\">k<"),
        "the underscript must be below: {out}"
    );
}

#[test]
fn fences_stretch_to_tall_content() {
    let html = r#"<math><mfenced open="[" close="]"><mtable><mtr><mtd><mi>x</mi></mtd></mtr><mtr><mtd><mi>y</mi></mtd></mtr></mtable></mfenced></math>"#;
    let out = rewrite_mathml(html);
    assert!(out.contains("scaleY("), "{out}");
    assert!(out.contains("cre-mtable"), "{out}");
    // The fence box takes the content height, so the stretched glyph has
    // something to line up with, and the scale makes up for the glyph's
    // own ink height.
    assert!(out.contains("height:"), "{out}");
    assert!(out.contains("line-height:"), "{out}");
}

#[test]
fn fences_cover_stacked_limits_and_table_rows() {
    // `(∑_{k=1}^{n} ...)`: the fence has to span the limits above and below
    // the operator, not just the operator's own line.
    let limits = rewrite_mathml(
        r#"<math display="block"><mrow><mo>(</mo><munderover><mo>∑</mo><mrow><mi>k</mi><mo>=</mo><mn>1</mn></mrow><mi>n</mi></munderover><mi>a</mi><mo>)</mo></mrow></math>"#,
    );
    let height = limits
        .split("height:")
        .nth(1)
        .and_then(|rest| rest.split("em").next())
        .and_then(|value| value.parse::<f32>().ok())
        .expect("fence height");
    assert!(height >= 2.0, "fence height {height} in {limits}");

    // A four-row determinant needs bars tall enough for every row.
    let matrix = rewrite_mathml(
        r#"<math><mrow><mo>|</mo><mtable><mtr><mtd><mn>1</mn></mtd></mtr><mtr><mtd><mn>2</mn></mtd></mtr><mtr><mtd><mn>3</mn></mtd></mtr><mtr><mtd><mn>4</mn></mtd></mtr></mtable><mo>|</mo></mrow></math>"#,
    );
    let height = matrix
        .split("height:")
        .nth(1)
        .and_then(|rest| rest.split("em").next())
        .and_then(|value| value.parse::<f32>().ok())
        .expect("bar height");
    assert!(height >= 4.5, "bar height {height} in {matrix}");
}

#[test]
fn mstyle_displaystyle_and_scriptlevel_apply() {
    // The W3C test suite raises the display style per formula with
    // `<mstyle displaystyle="true">`; without honouring it every `∑` kept
    // side scripts.
    let stacked = rewrite_mathml(
        r#"<math><mstyle displaystyle="true"><msubsup><mo>∑</mo><mi>i</mi><mi>n</mi></msubsup></mstyle></math>"#,
    );
    assert!(stacked.contains("cre-limits"), "{stacked}");
    let side = rewrite_mathml(
        r#"<math display="block"><mstyle displaystyle="false"><msubsup><mo>∑</mo><mi>i</mi><mi>n</mi></msubsup></mstyle></math>"#,
    );
    assert!(!side.contains("cre-limits"), "{side}");

    // `scriptlevel` sizes its content relative to the level it sits at.
    let small = rewrite_mathml(r#"<math><mstyle scriptlevel="1"><mi>x</mi></mstyle></math>"#);
    assert!(small.contains("font-size:0.700em"), "{small}");
    let same = rewrite_mathml(r#"<math><mstyle scriptlevel="0"><mi>x</mi></mstyle></math>"#);
    assert!(!same.contains("font-size"), "{same}");
}

#[test]
fn maction_renders_only_the_selected_child() {
    // The W3C test suite puts tooltip text in a second `maction` child;
    // drawing it would spill prose into the formula.
    let out = rewrite_mathml(
        r#"<math><maction actiontype="statusline"><mi>P</mi><mtext>Probability of event E</mtext></maction></math>"#,
    );
    assert!(out.contains("cre-mi"), "{out}");
    assert!(!out.contains("Probability"), "{out}");
    let second =
        rewrite_mathml(r#"<math><maction selection="2"><mi>a</mi><mi>b</mi></maction></math>"#);
    assert!(second.contains(">b<"), "{second}");
    assert!(!second.contains(">a<"), "{second}");
}

#[test]
fn movable_limits_follow_the_display_style() {
    // `∑` has movablelimits=true: display style stacks the scripts, inline
    // keeps them at the side — for `msubsup` and `munderover` alike.
    let display = rewrite_mathml(
        r#"<math display="block"><msubsup><mo>∑</mo><mrow><mi>i</mi></mrow><mi>n</mi></msubsup></math>"#,
    );
    assert!(display.contains("cre-limits"), "{display}");
    let inline = rewrite_mathml(
        r#"<math><msubsup><mo>∑</mo><mrow><mi>i</mi></mrow><mi>n</mi></msubsup></math>"#,
    );
    assert!(!inline.contains("cre-limits"), "{inline}");
    assert!(inline.contains("cre-script-stack"), "{inline}");
    let inline_under =
        rewrite_mathml(r#"<math><munderover><mo>∑</mo><mi>i</mi><mi>n</mi></munderover></math>"#);
    assert!(!inline_under.contains("cre-limits"), "{inline_under}");

    // The attribute overrides the operator's default in both directions.
    let fixed = rewrite_mathml(
        r#"<math display="block"><msubsup><mo movablelimits="false">∑</mo><mi>i</mi><mi>n</mi></msubsup></math>"#,
    );
    assert!(!fixed.contains("cre-limits"), "{fixed}");
    let integral =
        rewrite_mathml(r#"<math><munderover><mo>∫</mo><mi>a</mi><mi>b</mi></munderover></math>"#);
    assert!(integral.contains("cre-limits"), "{integral}");
}

#[test]
fn scripts_climb_a_tall_base() {
    // On a stretched fence the superscript belongs near the base's top;
    // a fixed shift would leave it halfway up (Chrome puts it at the top).
    let tall = rewrite_mathml(
        r#"<math><msup><mrow><mo>(</mo><mfrac><mn>1</mn><mn>2</mn></mfrac><mo>)</mo></mrow><mn>2</mn></msup></math>"#,
    );
    let shift = tall
        .split("cre-sup")
        .nth(1)
        .and_then(|rest| rest.split("vertical-align:").nth(1))
        .and_then(|rest| rest.split("em").next())
        .and_then(|value| value.parse::<f32>().ok())
        .expect("superscript shift");
    assert!(shift > 1.0, "shift {shift} in {tall}");

    // A plain glyph keeps the font's usual shift.
    let flat = rewrite_mathml(r#"<math><msup><mi>x</mi><mn>2</mn></msup></math>"#);
    let shift = flat
        .split("cre-sup")
        .nth(1)
        .and_then(|rest| rest.split("vertical-align:").nth(1))
        .and_then(|rest| rest.split("em").next())
        .and_then(|value| value.parse::<f32>().ok())
        .expect("superscript shift");
    assert!(shift < 0.8, "shift {shift} in {flat}");
}

#[test]
fn empty_script_slots_do_not_shift_the_other_script() {
    // `<msubsup><mi>a</mi><mi>k</mi><mrow/></msubsup>` is `a_k`: the empty
    // superscript must not make the subscript hang on the axis.
    let sub =
        rewrite_mathml(r#"<math><msubsup><mi>a</mi><mi>k</mi><mrow></mrow></msubsup></math>"#);
    assert!(sub.contains("cre-sub"), "{sub}");
    assert!(!sub.contains("cre-script-stack"), "{sub}");

    // ...and `<mrow/><mn>2</mn>` leaves a superscript.
    let sup =
        rewrite_mathml(r#"<math><msubsup><mi>x</mi><mrow></mrow><mn>2</mn></msubsup></math>"#);
    assert!(sup.contains("cre-sup"), "{sup}");
    assert!(!sup.contains("cre-script-stack"), "{sup}");

    // Both present keeps the stacked pair.
    let both = rewrite_mathml(r#"<math><msubsup><mi>x</mi><mi>i</mi><mn>2</mn></msubsup></math>"#);
    assert!(both.contains("cre-script-stack"), "{both}");
}

#[test]
fn short_fences_stay_on_the_baseline() {
    // `(v_j - v_i)` next to a tall `∏`: a token-high fence must not be
    // stretched (and pinned to the line top), or it drifts away from the
    // expression it belongs to.
    let out = rewrite_mathml(
        r#"<math><mrow><munder><mo>∏</mo><mrow><mi>i</mi></mrow></munder><mo>(</mo><msub><mi>v</mi><mi>j</mi></msub><mo>)</mo></mrow></math>"#,
    );
    assert!(!out.contains("scaleY("), "{out}");
}

#[test]
fn vinculum_starts_at_the_surd_tip() {
    // The overbar is its own element anchored at the drawn surd's right
    // edge, so it cannot stick out to the left of the diagonal.
    let out = rewrite_mathml(r#"<math><msqrt><mi>x</mi></msqrt></math>"#);
    assert!(out.contains("cre-vinculum"), "{out}");
    let style = out
        .split("cre-vinculum")
        .nth(1)
        .and_then(|rest| rest.split("style=\"").nth(1))
        .and_then(|rest| rest.split('"').next())
        .expect("vinculum style");
    assert!(style.contains("left:"), "{style}");
    assert!(style.contains("right:0"), "{style}");
    assert!(
        !out.contains("border-top:1px solid currentColor; padding:0.12em"),
        "{out}"
    );
}

#[test]
fn fence_scale_makes_up_for_the_glyph_ink_height() {
    // A `(` paints about 0.86 em of ink, so a 2 em fence needs ~2.3x.
    let mut metrics = MathMetrics::default();
    let slot = FENCE_CHARS.iter().position(|ch| *ch == '(').unwrap();
    metrics.fence_ink[slot] = 0.86;
    let scale = fence_scale("(", 2.0, metrics);
    assert!((scale - 2.326).abs() < 0.01, "scale {scale}");
    // A glyph with full-height ink needs no correction.
    metrics.fence_ink[slot] = 1.0;
    assert!((fence_scale("(", 2.0, metrics) - 2.0).abs() < 0.001);
}

#[test]
fn stretched_fences_are_centred_on_the_content() {
    // A glyph whose ink sits low in the em: scaling about the box centre
    // would push it further down, so the style has to lift it back.
    let mut metrics = MathMetrics::default();
    let slot = FENCE_CHARS.iter().position(|ch| *ch == '{').unwrap();
    metrics.fence_ink[slot] = 0.8;
    metrics.fence_center[slot] = 0.1;
    metrics.ascent = 0.9;
    metrics.descent = 0.25;
    // offset = (0.9 - 0.25) / 2 - 0.1 = 0.225; scale = 4.5 / 0.8 = 5.625
    let style = stretched_fence_style("{", 4.5, 4.5, 0.0, metrics);
    assert!(style.contains("height:4.500em"), "{style}");
    assert!(style.contains("vertical-align:top"), "{style}");
    assert!(style.contains("scaleY(5.625)"), "{style}");
    assert!(style.contains("translateY(-1.266em)"), "{style}");

    // An ink centre that already matches the baseline centre needs no
    // shift at all.
    metrics.fence_center[slot] = (metrics.ascent - metrics.descent) / 2.0;
    let centred = stretched_fence_style("{", 4.5, 4.5, 0.0, metrics);
    assert!(centred.contains("translateY(0.000em)"), "{centred}");

    // A fence whose content paints above its line box (a superscript) has
    // to grow past the box while the box keeps the line height.
    metrics.fence_center[slot] = 0.1;
    let grown = stretched_fence_style("{", 1.0, 1.5, 0.0, metrics);
    assert!(grown.contains("height:1.000em"), "{grown}");
    assert!(grown.contains("scaleY(1.875)"), "{grown}");
    assert!(grown.contains("translateY(-0.172em)"), "{grown}");
}

#[test]
fn mfenced_uses_the_same_stretch_and_centring() {
    let out = rewrite_mathml(
        r#"<math><mfenced open="{"><mtable><mtr><mtd><mn>1</mn></mtd></mtr><mtr><mtd><mn>2</mn></mtd></mtr></mtable></mfenced></math>"#,
    );
    assert!(
        out.contains("vertical-align:top;transform:translateY("),
        "{out}"
    );
}

#[test]
fn multi_character_identifiers_are_upright() {
    let single = rewrite_mathml(r#"<math><mi>x</mi></math>"#);
    let multi = rewrite_mathml(r#"<math><mi>lim</mi></math>"#);
    assert!(single.contains("class=\"cre-mi\""), "{single}");
    assert!(multi.contains("cre-mi-upright"), "{multi}");
}

#[test]
fn unary_minus_uses_tight_spacing() {
    let unary =
        rewrite_mathml(r#"<math><mrow><mo>−</mo><msup><mi>x</mi><mn>2</mn></msup></mrow></math>"#);
    assert!(unary.contains("cre-mo-unary"), "{unary}");
    let binary = rewrite_mathml(r#"<math><mrow><mi>x</mi><mo>+</mo><mn>4</mn></mrow></math>"#);
    assert!(binary.contains("cre-mo-bin"), "{binary}");
}

#[test]
fn display_limits_differ_for_integrals_and_sums() {
    let integral = rewrite_mathml(
        r#"<math display="block"><msubsup><mo>∫</mo><mi>a</mi><mi>b</mi></msubsup></math>"#,
    );
    assert!(integral.contains("cre-script-stack"), "{integral}");
    assert!(!integral.contains("cre-limits"), "{integral}");
    let sum = rewrite_mathml(
        r#"<math display="block"><msubsup><mo>∑</mo><mi>i</mi><mi>n</mi></msubsup></math>"#,
    );
    assert!(sum.contains("cre-limits"), "{sum}");
}

#[test]
fn fences_stretch_only_to_their_content() {
    let out = rewrite_mathml(
        r#"<math><mrow><mi>f</mi><mo>(</mo><mi>x</mi><mo>)</mo><mo>=</mo><mo>(</mo><mfrac><mn>1</mn><mn>2</mn></mfrac><mo>)</mo></mrow></math>"#,
    );
    // The first pair encloses a single `x`, so it stays at normal size.
    let first_open = out.find("cre-fence").unwrap();
    let first_end = out[first_open..].find('>').unwrap() + first_open;
    assert!(!out[first_open..first_end].contains("scaleY"), "{out}");
    // The second pair encloses the fraction and stretches.
    assert!(out.contains("scaleY("), "{out}");
}

#[test]
fn table_css_resets_book_table_styles() {
    assert!(CSS.contains("width: auto !important"), "{CSS}");
    assert!(CSS.contains(".cre-mtable td"), "{CSS}");
    assert!(CSS.contains("border: none !important"), "{CSS}");
}

#[test]
fn menclose_notations_add_sides_and_strikes() {
    let out = rewrite_mathml(
        r#"<math><menclose notation="box updiagonalstrike"><mi>x</mi></menclose></math>"#,
    );
    assert!(out.contains("border:1px solid currentColor"), "{out}");
    assert!(out.contains("cre-strike-diag"), "{out}");
    // The strike rises left to right.
    assert!(out.contains("transform:rotate(-"), "{out}");
    let diag = rewrite_mathml(
        r#"<math><menclose notation="downdiagonalstrike"><mi>x</mi></menclose></math>"#,
    );
    assert!(diag.contains("transform:rotate("), "{diag}");
    assert!(diag.contains("cre-strike-diag"), "{diag}");
}

#[test]
fn menclose_diagonal_follows_the_content_aspect() {
    // A wide radicand inside a fraction gives a shallow strike, not 45
    // degrees, so it lands on the corners of the box.
    let out = rewrite_mathml(
        r#"<math><menclose notation="updiagonalstrike"><mfrac><msup><mi>x</mi><mn>2</mn></msup><msqrt><mrow><mn>1</mn><mo>+</mo><msup><mi>x</mi><mn>4</mn></msup></mrow></msqrt></mfrac></menclose></math>"#,
    );
    let angle = out
        .split("transform:rotate(-")
        .nth(1)
        .and_then(|rest| rest.split("deg").next())
        .and_then(|value| value.parse::<f32>().ok())
        .expect("strike angle");
    assert!(angle < 42.0, "angle {angle} in {out}");
}

#[test]
fn multiscripts_render_pre_and_post_pairs() {
    let out = rewrite_mathml(
        r#"<math><mmultiscripts><mi>X</mi><mn>1</mn><mn>2</mn><mprescripts/><mn>3</mn><mn>4</mn></mmultiscripts></math>"#,
    );
    assert!(out.contains("cre-mmultiscripts"), "{out}");
    assert!(out.contains("cre-ms-pre"), "{out}");
    // post pair 1/2 and pre pair 3/4 both appear as stacked columns.
    assert_eq!(out.matches("cre-script-stack").count(), 2, "{out}");
    let pre = out.find("cre-ms-pre").unwrap();
    let base = out.find(">X<").unwrap();
    assert!(pre < base, "pre-scripts must come before the base: {out}");
}

#[test]
fn metrics_override_script_size_and_rules() {
    let font = MathFont {
        family: "Test Math".to_string(),
        metrics: MathMetrics {
            script_scale: 0.8,
            fraction_rule: 0.04,
            sup_shift_up: 0.6,
            ..MathMetrics::default()
        },
    };
    let css = css(Some(&font));
    assert!(css.contains("font-size: 0.800em"), "{css}");
    assert!(css.contains("vertical-align: 0.600em"), "{css}");
    assert!(css.contains("border-bottom-width: 0.040em"), "{css}");
    assert!(css.contains("font-family: \"Test Math\", serif"), "{css}");
}

#[test]
fn presentation_attributes_and_author_classes_are_kept() {
    // The W3C `mathml-020` styling test and the `mathml-021` CSS test.
    let html = r##"<math class="basic"><mtable mathbackground="#FFFFE0" frame="dashed"><mtr><mtd><mpadded width="+0.2em" height="+0.2em" depth="+0.2em"><mstyle mathcolor="#000000"><mrow><mn>2</mn><mo mathsize="150%">+</mo><mstyle mathbackground="green" mathcolor="white" mathvariant="bold"><mi class="test2">x</mi></mstyle></mrow></mstyle></mpadded></mtd></mtr></mtable></math>"##;
    let out = rewrite_mathml(html);
    assert!(out.contains("class=\"cre-math basic\""), "{out}");
    assert!(out.contains("background-color:#FFFFE0"), "{out}");
    assert!(out.contains("border:1px dashed"), "{out}");
    assert!(out.contains("padding-right:0.2em"), "{out}");
    assert!(out.contains("padding-top:0.2em"), "{out}");
    assert!(out.contains("padding-bottom:0.2em"), "{out}");
    assert!(out.contains("font-size:150%"), "{out}");
    assert!(out.contains("background-color:green"), "{out}");
    assert!(out.contains("color:white"), "{out}");
    assert!(out.contains("font-weight:bold"), "{out}");
    assert!(out.contains("class=\"cre-mi-upright test2\""), "{out}");
}

#[test]
fn author_classes_on_operators_survive() {
    let out = rewrite_mathml(
        r#"<math><mi>a</mi><mo class="test1">+</mo><mi class="test2">x</mi></math>"#,
    );
    assert!(out.contains("class=\"cre-mo cre-mo-bin test1\""), "{out}");
    assert!(out.contains("class=\"cre-mi test2\""), "{out}");
}

#[test]
fn table_frame_rowlines_and_columnlines_are_emitted() {
    // The W3C mathml-060/061 tables: an outer frame plus internal row and
    // column rules, with the value list repeated for the remaining gaps.
    let out = rewrite_mathml(
        r#"<math><mtable frame="solid" rowlines="dashed" columnlines="dashed none none"><mtr><mtd><mn>1</mn></mtd><mtd><mn>2</mn></mtd><mtd><mn>3</mn></mtd></mtr><mtr><mtd><mn>4</mn></mtd><mtd><mn>5</mn></mtd><mtd><mn>6</mn></mtd></mtr></mtable></math>"#,
    );
    assert!(out.contains("border:1px solid"), "{out}");
    assert!(
        out.contains(
            "repeating-linear-gradient(to right, currentColor 0 2px, transparent 2px 4px)"
        ),
        "{out}"
    );
    assert_eq!(
        out.matches(
            "repeating-linear-gradient(to bottom, currentColor 0 2px, transparent 2px 4px)"
        )
        .count(),
        2,
        "the first column gap is dashed in both rows: {out}"
    );
    assert!(!out.contains("border-left:1px none"), "{out}");
}

#[test]
fn table_rowalign_is_applied_per_row() {
    let out = rewrite_mathml(
        r#"<math><mtable rowalign="top bottom"><mtr><mtd><mn>1</mn></mtd></mtr><mtr><mtd><mn>2</mn></mtd></mtr></mtable></math>"#,
    );
    assert!(out.contains("vertical-align:top"), "{out}");
    assert!(out.contains("vertical-align:bottom"), "{out}");
}

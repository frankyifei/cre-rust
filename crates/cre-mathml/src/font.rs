//! Math-capable font discovery from the reader font files.
use crate::FENCE_CHARS;
use crate::MathMetrics;
use crate::metrics::font_family_name;

/// A math-capable font found among the reader's loaded fonts.
///
/// Chromium's MathML stylesheet sets `font-family: math`, which resolves to the
/// platform math font (Cambria Math on Windows). There is no `math` generic
/// family in Blitz, so `cre-lib` finds a loaded font with an OpenType MATH table
/// (KOReader ships FreeSerif, which has one) and this type carries its family
/// name plus the metrics used by the generated CSS.
#[derive(Clone, Debug)]
pub struct MathFont {
    /// Family name to put in front of the math font stack.
    pub family: String,
    /// Typographic constants read from the same face.
    pub metrics: MathMetrics,
}

impl MathFont {
    /// Loads a font file (or TTC face) and returns it if it has a MATH table.
    pub fn from_font_path(path: &std::path::Path) -> Option<Self> {
        let data = std::fs::read(path).ok()?;
        Self::from_font_data(&data)
    }

    /// Finds the first face of one font blob with an OpenType MATH table.
    pub fn from_font_data(data: &[u8]) -> Option<Self> {
        let face_count = ttf_parser::fonts_in_collection(data).unwrap_or(1);
        for index in 0..face_count {
            let Ok(face) = ttf_parser::Face::parse(data, index) else {
                continue;
            };
            if face.tables().math.is_none() {
                continue;
            }
            let Some(family) = font_family_name(&face) else {
                continue;
            };
            if let Some(metrics) = metrics_for_face(&face) {
                return Some(Self { family, metrics });
            }
        }
        None
    }
    /// Finds the first font with an OpenType MATH table.
    pub fn from_font_datas<'a>(datas: impl IntoIterator<Item = &'a [u8]>) -> Option<Self> {
        datas.into_iter().find_map(Self::from_font_data)
    }
}

fn metrics_for_face(face: &ttf_parser::Face<'_>) -> Option<MathMetrics> {
    let units_per_em = f32::from(face.units_per_em());
    if units_per_em <= 0.0 {
        return None;
    }
    let constants = face.tables().math?.constants?;
    let em = |value: i16| value as f32 / units_per_em;
    let script_scale = f32::from(constants.script_percent_scale_down()) / 100.0;
    let mut metrics = MathMetrics::default();
    let sup = em(constants.superscript_shift_up().value);
    if sup > 0.0 {
        metrics.sup_shift_up = sup;
    }
    let sub = em(constants.subscript_shift_down().value);
    if sub > 0.0 {
        metrics.sub_shift_down = sub;
    }
    if (0.5..0.9).contains(&script_scale) {
        metrics.script_scale = script_scale;
    }
    let rule = em(constants.fraction_rule_thickness().value);
    if rule > 0.0 {
        metrics.fraction_rule = rule;
    }
    let radical_rule = em(constants.radical_rule_thickness().value);
    if radical_rule > 0.0 {
        metrics.radical_rule = radical_rule;
    }
    let min_height = f32::from(constants.delimited_sub_formula_min_height()) / units_per_em;
    if min_height >= 0.5 {
        metrics.delimited_min_height = min_height;
    }
    let axis = em(constants.axis_height().value);
    if axis > 0.0 {
        metrics.axis_height = axis;
    }
    let ascent = f32::from(face.ascender()) / units_per_em;
    let descent = -f32::from(face.descender()) / units_per_em;
    if (0.5..2.0).contains(&ascent) && (0.0..1.0).contains(&descent) {
        metrics.ascent = ascent;
        metrics.descent = descent;
    }
    // How tall each fence glyph's ink actually is, in `em`, and where its
    // centre sits: a stretched fence must not be scaled by the content height
    // alone (it would end up short by the glyph's side bearings), and scaling
    // it about the box centre moves its ink off-centre unless the glyph's own
    // centre is taken into account.
    for (slot, ch) in FENCE_CHARS.iter().enumerate() {
        let Some(glyph) = face.glyph_index(*ch) else {
            continue;
        };
        let Some(bounds) = face.glyph_bounding_box(glyph) else {
            continue;
        };
        let ink = (f32::from(bounds.y_max) - f32::from(bounds.y_min)) / units_per_em;
        if ink > 0.3 && ink < 2.0 {
            metrics.fence_ink[slot] = ink;
            metrics.fence_center[slot] =
                (f32::from(bounds.y_max) + f32::from(bounds.y_min)) / 2.0 / units_per_em;
        }
    }
    Some(metrics)
}

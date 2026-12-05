//! OpenType MATH constants and their fallback defaults.

pub(crate) fn font_family_name(face: &ttf_parser::Face<'_>) -> Option<String> {
    let names = face.names();
    let unicode_name = |name_id: u16| {
        names
            .into_iter()
            .find(|name| name.name_id == name_id && name.is_unicode())
            .and_then(|name| name.to_string())
    };
    unicode_name(ttf_parser::name_id::TYPOGRAPHIC_FAMILY)
        .or_else(|| unicode_name(ttf_parser::name_id::FAMILY))
}

pub(crate) fn metrics_for_face(face: &ttf_parser::Face<'_>) -> Option<MathMetrics> {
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

///
/// Falls back to the values crengine and Chrome's default math layout use when
/// the reader's font has no MATH table (most text fonts do not; DejaVu does).
#[derive(Clone, Copy, Debug)]
pub struct MathMetrics {
    /// Superscript baseline shift up.
    pub sup_shift_up: f32,
    /// Subscript baseline shift down.
    pub sub_shift_down: f32,
    /// Script font size as a fraction of the base size.
    pub script_scale: f32,
    /// Fraction rule thickness.
    pub fraction_rule: f32,
    /// Radical/overbar rule thickness.
    pub radical_rule: f32,
    /// Minimum height of a delimited sub-formula (the smallest fence).
    pub delimited_min_height: f32,
    /// Axial height of the math axis.
    pub axis_height: f32,
    /// Ink height of each fence glyph (see [`FENCE_CHARS`]), in `em`.
    pub fence_ink: [f32; FENCE_CHARS.len()],
    /// Height of each fence glyph's ink centre above the baseline, in `em`.
    pub fence_center: [f32; FENCE_CHARS.len()],
    /// Font ascent above the baseline, in `em`.
    pub ascent: f32,
    /// Font descent below the baseline, in `em`.
    pub descent: f32,
}

/// Fence glyphs whose ink height is read from the MATH font, in the order of
/// [`MathMetrics::fence_ink`].
pub const FENCE_CHARS: [char; 12] = ['(', ')', '[', ']', '{', '}', '|', '‖', '⟨', '⟩', '⌈', '⌊'];

impl Default for MathMetrics {
    fn default() -> Self {
        Self {
            sup_shift_up: 0.55,
            sub_shift_down: 0.25,
            script_scale: 0.7,
            fraction_rule: 0.05,
            radical_rule: 0.05,
            delimited_min_height: 1.15,
            axis_height: 0.25,
            fence_ink: [0.78; FENCE_CHARS.len()],
            fence_center: [0.29; FENCE_CHARS.len()],
            ascent: 0.9,
            descent: 0.25,
        }
    }
}

impl MathMetrics {
    /// Reads the MATH constants from the first font that has them.
    pub fn from_font_datas<'a>(datas: impl IntoIterator<Item = &'a [u8]>) -> Option<Self> {
        datas.into_iter().find_map(Self::from_font_data)
    }

    /// Reads the MATH constants from one font file.
    pub fn from_font_data(data: &[u8]) -> Option<Self> {
        let face = ttf_parser::Face::parse(data, 0).ok()?;
        metrics_for_face(&face)
    }
}

//! OpenType MATH constants and their fallback defaults.

pub(crate) fn font_family_name(font: &skrifa::FontRef<'_>) -> Option<String> {
    use skrifa::MetadataProvider as _;

    // The math font only needs a family name for the generated CSS; the first
    // record of each id is enough (ttf-parser picked the first Unicode one).
    let first_name = |id| {
        font.localized_strings(id)
            .next()
            .map(|name| name.to_string())
            .filter(|name| !name.is_empty())
    };
    first_name(skrifa::string::StringId::TYPOGRAPHIC_FAMILY_NAME)
        .or_else(|| first_name(skrifa::string::StringId::FAMILY_NAME))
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
